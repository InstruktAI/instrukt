---
source_sha256: 96a50447fd76199eb01bc0aeb5f0d2e2a660ac8774c7f3343664c5dc07fa5c64
model: claude-opus-5-6
---
- MUST read company/procedure/onboarding/services/overview.
- goal = people of the company who choose to have their phone record where they worked; company's unattended round turns that into proposed hours; one Traccar server serves every company, a company reaches its own phones only.
- preconditions = platform operator runs it (needs Traccar administrator, company secrets, company ERPNext administration); shared Traccar runs with MCP server on and its deployment deletes old locations and those of removed phones; company ERPNext connected (`company/procedure/onboarding/services/erpnext`), people have staff records with logins.

## Steps

1. MUST give each company its own public HTTPS phone address -- company can move servers without touching a phone; name neutral, visible to anyone, NEVER tells which company it serves.
2. MUST as administrator create ordinary Traccar user: unlimited devices, no administrator, manager or server rights -- such a user sees its own phones only ([user management](https://www.traccar.org/user-management/)); as that user request token with expiry years ahead (without one it ends after a week); store `Bearer <token>` in company home's secrets; administrator's own login stays with the deployment.
3. MUST declare through `company/procedure/onboarding/service-connection`: `mcp.traccar` with `url: https://<traccar-host>/api/mcp`, `description: Places recorded by people's phones, read by the unattended hours round only. Phones send to https://<phone-address>/.`, `login: ${TRACCAR_LOGIN}`.
- declaration carries no `speaker_login` -> no conversation with a person reads anyone's places, administrators included; only unattended work can (`general/principle/agent-boundaries`).
- description = where the company's agent finds the phone address for an invitation.
4. MUST give company's ERPNext declaration a `login` of its own (company's unattended ERPNext user) next to `speaker_login: sign-in` -- round reads staff records, hours, customers, projects and tasks with it.
5. MUST make a random code of at least 16 characters per person; as company's Traccar user register device with code as `uniqueId` and neutral `name` (unregistered phone is refused); write same code into person's ERPNext staff record field `attendance_device_id` -- joins phone to person without Traccar holding a name.
- code lets its holder report places as that person -> appears in no chat, document or log.
6. MUST set company `timezone` and add the round to `procedures` with its advised schedule; `instrukt docs index --areas procedure --domain erpnext` lists it and the invitation procedure.
7. MUST prove: administrator asks company's agent to invite one person; proven when that phone shows online in Traccar and next round sends a proposal for a real visit.

## Removing a person or a company

- person: MUST delete device in Traccar and clear code in staff record; Traccar keeps places of a deleted device, deployment's clean-up removes them.
- company: delete its devices first, then its user, then declaration, secret and round.

## Outputs

- outputs = Traccar user and phone address, token in company secrets; `mcp.traccar`, ERPNext `login`, `timezone` and round in committed `company.yaml`; registered device and staff-record code per person who may join.

## Recovery

- server answers 401 -> it takes a token, not name and password; replace expired | revoked token in company secrets.
- phone refused | never appears -> code not registered or differs from invitation; compare device `uniqueId` with staff record.
- proposal shows another person's day -> two staff records or two phones share one code; give each person a new code and invite again.
