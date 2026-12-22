---
source_sha256: 6fda0e16efe6a294c7804a15ce8e007a7cc0997b41da690115244d9810fa5456
model: claude-opus-5-6
---
- MUST read company/procedure/onboarding/services/overview.
- goal = people of the company who choose to have their phone record where they worked; company's unattended round turns that into proposed hours; one Traccar server serves every company, a company reaches its own phones only.
- preconditions = platform operator runs it (needs Traccar administrator, company secrets, company ERPNext administration); shared Traccar runs with MCP server on and its deployment looks up addresses itself, deletes old locations and those of removed phones, and runs phone sync of step 5; company ERPNext connected (`company/procedure/onboarding/services/erpnext`), people have staff records with logins.

## Steps

1. MUST give company its phone address `https://<company>.traccar.instrukt.ai/` (company's key, as every service of a company has its address); add name to deployment's public route for phones -- name per company lets it move to another server without touching a phone.
2. MUST as administrator create ordinary Traccar user: unlimited devices, no administrator, manager or server rights -- such a user sees its own phones only ([user management](https://www.traccar.org/user-management/)); as that user request token with expiry years ahead (without one it ends after a week); store `Bearer <token>` in company home's secrets; administrator's own login stays with the deployment.
3. MUST declare through `company/procedure/onboarding/service-connection`: `mcp.traccar` with `url: https://<traccar-host>/api/mcp`, `description: Places recorded by people's phones, read by the unattended hours round only.`, `login: ${TRACCAR_LOGIN}`.
- declaration carries no `speaker_login` -> a conversation with company's agent cannot read anyone's places, for administrators either; company's own routines can (`general/principle/agent-boundaries`): the hours round and any other one company turns on; adding a routine there = change to company configuration, its review decides whether that routine may work with people's places.
4. MUST create two unattended users in company's ERPNext: (a) the user company's routines work under, for the hours round reading staff records, hours, absences, customers, projects, tasks = `login` of company's ERPNext declaration next to `speaker_login: sign-in`, no role that reads or changes phone codes, so no `HR User`; (b) phone sync's own user, writes the codes, holds `HR User`, key exists only in the sync's secret -- company's agent and its routines never hold a login that can read or change a phone code.
5. MUST add company to phone sync: its ERPNext address, phone sync's ERPNext login and Traccar login of step 2 into sync's secret in the deployment -> every active staff record with a login gets a random code in `attendance_device_id` within minutes and a Traccar phone with that code, named by staff record ID; unknown phone refused; Traccar holds no person's name.
- code lets its holder report places as that person -> appears only in that person's own invitation.
6. MUST set company `timezone` and add the round to `procedures` with its advised schedule; it is one of ERPNext's published procedures, which `instrukt docs index` lists together with the invitation procedure.
7. MUST prove: administrator asks company's agent to invite one person, or to welcome everyone, which includes the invitation (`company/procedure/onboarding/person`); proven when that phone shows online in Traccar and next round sends a proposal for a real visit.

## Removing a person or a company

- person: staff record marked as left -> phone loses access within minutes, phone and places deleted a week later; clearing `attendance_device_id` does same for one code and gives person a new one.
- company: take out of phone sync first, then delete its phones and user, then declaration, secret and round.

## Outputs

- outputs = Traccar user and phone address, token in company secrets; `mcp.traccar`, ERPNext `login`, `timezone` and round in committed `company.yaml`; Traccar phone and staff-record code per person with a login.

## Recovery

- server answers 401 -> it takes a token, not name and password; replace expired | revoked token in company secrets.
- staff record with login gets no code -> phone sync restarts repeatedly while a company's ERPNext or Traccar refuses it, log names refusal; correct that login.
- phone refused | never appears -> its code differs from staff record, usually because person got a new one; invite again.
- proposal shows another person's day -> two phones share one code; clear it in staff record, wait for new one, invite again.
