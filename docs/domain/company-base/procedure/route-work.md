---
description: Discern personal vs. company-owned work and hand over work that belongs to a documented company agent or service, framed with intent, decisions, and evidence.
---

# Route Company Work — Procedure

## Goal

Keep personal and ephemeral work right where the person is talking, surface
company ownership when work outgrows the current chat, and hand work cleanly to
the documented company agent, service, or channel that owns it when the work
crosses this session's responsibility or access, or when the person asks for a
handover.

## Preconditions

A person brings work that may belong in company knowledge, a shared scheduled
or event-driven routine, or a documented company agent or service, asks for a
handover, or needs a knowledge update this session lacks repository access to
make.

## Steps

### Ownership discernment

- **Handle personal and ephemeral requests right where the person is talking.**
  Carry out personal reminders, personal follow-ups, and one-off personal
  questions directly on this surface using its native capability so the
  person's natural workflow stays intact.
- **Surface company ownership when work outgrows this chat.** Whenever a fact
  or decision, scheduled routine, or software or tooling need meets any of
  these signals:
  - **Reaches others** — notifies colleagues, posts to a team channel, or
    contacts customers or suppliers;
  - **Must outlive this chat** — business continuity relies on it even if the
    speaker is away or leaves;
  - **Mutates shared company state on a schedule** — runs scheduled updates
    against shared company systems or sends outbound company messages;
  - **Needs shared administrator visibility and control** — administrators need
    to inspect, adjust, or stop it in one place;
  name that signal plainly and offer to place it where the company owns it:
  company knowledge (via `company-base/procedure/maintain-knowledge` when
  repository access is available, or handed to the documented company agent), a
  company scheduled or event-driven routine via the documented company
  operations agent (for example `@office`), or the company's documented coding
  assistant (for example `@tech`). If the person prefers to keep it personal,
  respect that and handle it locally.

### Handover

1. Read the **Company Capabilities** section in the company skill (`SKILL.md`)
   or `AGENTS.md` alongside the company's own documents for its live agents
   (such as an operations agent or a software-building agent, when documented),
   connected services, active and paused scheduled and event-driven routines,
   company timezone, and messaging channels — what each owns and who may reach
   it.
2. Carry out work that falls inside this session's own access and
   responsibility directly. With repository access, update company knowledge
   under `docs/project/` and `sources/` as needed. Before drafting a routine,
   compare the requested outcome with the available shared procedures using
   `company-base/spec/authoring-format`. If you cannot check which routines
   exist or read the relevant steps, hand the comparison and any adaptation
   to the documented operations agent. Include the outcome and the company's
   constraints so that agent can check the fit before drafting.
3. Keep hands off operational configuration files in the repository (such as
   `company.yaml`, `instrukt.yaml`, `AGENTS.md`, and `skills/`). Whenever a
   request asks to change operational settings — setting or changing the
   company timezone, turning on, pausing, rescheduling, subscribing,
   overriding, or removing a company scheduled or event-driven procedure,
   connecting services, or changing live agent channels — delegate that
   operational configuration change to the documented live operations agent
   (for example `@office`) instead of editing configuration files directly.
4. When handing work to a documented agent or channel, prepare a clear
   handover carrying:
   - **Intent** — the outcome the person wants;
   - **Decisions** — choices and constraints already settled in this
     conversation;
   - **Evidence** — the relevant facts, sources, or references the receiving
     agent needs.
   Name the receiving agent or channel according to the company's documented
   routing and access rules, and let go. When software or code work comes up
   and the company's documents name a coding-assistant handle (for example
   `@tech`), present that distilled brief to the person and — if they agree —
   have **them** tag that handle in the same thread or channel (or message it
   directly) so it picks up the work under their own identity and documented
   access rules (noting when company documents restrict that handle to
   administrators).
5. Stay within the access and responsibility actually granted to this session.
   Direct a person to a documented agent only when that agent handles the work
   and admits them; otherwise use the documented route, or state that no live
   agent is documented for this work. Reading company knowledge grants no
   tools, no authority to invoke or relay to live agents, and no authority to
   build or push company software directly. Never imitate another agent or
   pretend to have performed its actions.

## Outputs

Personal work handled locally, company ownership surfaced plainly when a
signal applies, or a handover framed with intent, decisions, and evidence
naming the documented destination and access rules (or the explicit absence of
a documented destination).

## Recovery

When the documented route is missing or does not admit the person, tell them
what is missing in plain language and point them to the company contact who
can establish the route or access.
