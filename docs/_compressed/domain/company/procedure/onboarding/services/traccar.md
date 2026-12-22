---
source_sha256: f83e6f5d28c3f339fee0300b86784fe2b2ce8bcc5a1924199152ab1d27ea0f57
model: claude-opus-5-6
---
- MUST read company/procedure/onboarding/services/overview.
- goal = people of the company who choose to have their phone record where they worked; company's unattended round turns that into proposed hours; one Traccar server serves every company, a company reaches its own phones only.
- preconditions = platform operator runs it (needs Traccar administrator, company secrets, company ERPNext administration); shared Traccar runs with MCP server on and its deployment looks up addresses itself, deletes old locations and those of removed phones, drops locations outside working hours before storing (`filter.calendar`), keeps locations out of its backups, and runs phone sync of step 6; company ERPNext connected (`company/procedure/onboarding/services/erpnext`), people have staff records with logins.

## Steps

1. MUST give company its phone address `https://<company>.traccar.instrukt.ai/` (company's key, as every service of a company has its address); add name to deployment's public route for phones -- name per company lets it move to another server without touching a phone.
2. MUST as administrator create ordinary Traccar user: unlimited devices, no administrator, manager or server rights -- such a user sees its own phones only ([user management](https://www.traccar.org/user-management/)); as that user request token with expiry years ahead (without one it ends after a week); store `Bearer <token>` in company home's secrets; administrator's own login stays with the deployment.
3. MUST declare through `company/procedure/onboarding/service-connection`: `mcp.traccar` with `url: https://<traccar-host>/api/mcp`, `description: Places recorded by people's phones, read by the unattended hours round only.`, `login: ${TRACCAR_LOGIN}`.
- declaration carries no `speaker_login` -> nobody can look up a place by asking company's agent, admins included; what runs under company's own login can: the hours round, work an admin has put on a timer; NEVER use places for anything but a person's hours -- people were told so.
4. MUST create two unattended users in company's ERPNext: (a) the user company's own work runs under when nobody is asking, for the hours round reading staff records, hours, absences, customers, projects, tasks = `login` of company's ERPNext declaration next to `speaker_login: sign-in`; (b) phone sync's own user, writes the codes, holds `HR User` only, key exists only in the sync's secret.
5. MUST see that everyone's working days and hours are in ERPNext (recorded when a person is added there, by its own procedure for that); ask company's administrator for whoever has none -- until then deployment's usual working hours count for them.
- app sends day and night; a location is stored only within its person's own working days and hours, never on a day they are away | on holiday in ERPNext; what turns out to be such a day is deleted.
6. MUST add company to phone sync: its ERPNext address, phone sync's ERPNext login and Traccar login of step 2 into sync's secret in the deployment -> every active staff record with a login gets a random code in `attendance_device_id` within minutes and a Traccar phone with that code, named by staff record ID; unknown phone refused; Traccar holds no person's name.
- code lets its holder report places as that person -> appears only in that person's own invitation.
7. MUST set company `timezone` and add the round to `procedures` with its advised schedule; it is one of ERPNext's published procedures, which `instrukt docs index` lists together with the invitation procedure.
8. MUST prove: administrator asks company's agent to invite one person, or to welcome everyone, which includes the invitation (`company/procedure/onboarding/person`); proven when that phone shows online in Traccar and next round sends a proposal for a real visit; a location sent outside that person's working hours does not show up in Traccar.

## Removing a person or a company

- person: staff record marked as left -> phone loses access within minutes, phone and places deleted a week later; clearing `attendance_device_id` does same for one code and gives person a new one.
- company: take out of phone sync first, then delete its phones, its calendars with people's working hours and its user, then declaration, secret and round.

## Outputs

- outputs = Traccar user and phone address, token in company secrets; `mcp.traccar`, ERPNext `login`, `timezone` and round in committed `company.yaml`; Traccar phone and staff-record code per person with a login.

## Recovery

- server answers 401 -> it takes a token, not name and password; replace expired | revoked token in company secrets.
- staff record with login gets no code -> phone sync restarts repeatedly while a company's ERPNext or Traccar refuses it, log names refusal; correct that login.
- phone refused | never appears -> its code differs from staff record, usually because person got a new one; invite again.
- proposal shows another person's day -> two phones share one code; clear it in staff record, wait for new one, invite again.
