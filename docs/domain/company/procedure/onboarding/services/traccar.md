---
description: Connect a company to the shared Traccar server for automatic hours — a login limited to the company's own phones, one phone address per company, a code per person given automatically, the round that proposes hours, and removal.
visibility: local
---

# Traccar Service Onboarding — Procedure

## Required reads

- [company/procedure/onboarding/services/overview](overview.md)

## Goal

People of the company who choose to can have their phone record where they worked, and the
company's unattended round turns that into proposed hours. One Traccar server serves every
company; a company reaches its own phones only.

## Preconditions

- The platform operator runs this procedure: it needs Traccar's administrator, the company's
  secrets and the company's ERPNext administration.
- The shared Traccar server runs with its MCP server switched on. Its deployment looks up
  addresses itself, deletes old locations and those of removed phones, drops locations
  outside working hours before storing them (`filter.calendar`), keeps locations out of its
  backups, and runs the phone sync of step 6.
- The company's ERPNext site is connected (`company/procedure/onboarding/services/erpnext`)
  and its people have staff records with their logins.

## Steps

1. **Give the company its phone address.** Phones send to
   `https://<company>.traccar.instrukt.ai/`, with the company's key, as every service of a
   company has its address. Add that name to the deployment's public route for phones. A name
   per company lets a company move to another server without touching a phone.
2. **Create the company's login in Traccar.** As administrator, create an ordinary user with
   an unlimited number of devices and no administrator, manager or server rights. Traccar
   shows such a user its own phones only
   ([user management](https://www.traccar.org/user-management/)). As that user, request a
   token with an expiry years ahead; without one it ends after a week. Store
   `Bearer <token>` in the company home's secrets. The administrator's own login stays with
   the deployment.
3. **Declare the server** through `company/procedure/onboarding/service-connection`:

   ```yaml
   mcp:
     traccar:
       url: https://<traccar-host>/api/mcp
       description: Places recorded by people's phones, read by the unattended hours round only.
       login: ${TRACCAR_LOGIN}
   ```

   The declaration carries no `speaker_login`, so nobody can look up a place by asking the
   company's agent, administrators included. What runs under the company's own login can: the
   hours round, and work an administrator has put on a timer. People were told that their
   places are used for their hours only, so places are used for nothing else.
4. **Create two unattended users in the company's ERPNext.** One is the user the company's
   own work runs under when nobody is asking. For the hours round it reads staff records,
   hours, absences, customers, projects and tasks. It becomes the `login` of the company's
   ERPNext declaration, next to `speaker_login: sign-in`. The other belongs to the phone
   sync, which writes the codes: it holds `HR User` only, and its key exists only in the
   sync's secret.
5. **See that everyone's working days are in ERPNext.** The app sends day and night. A
   location is stored only within its person's own working days and hours, and never on a day
   they are away or on holiday in ERPNext; what turns out to be such a day is deleted. Those
   days and hours are recorded when a person is added to ERPNext, by its own procedure for
   that. Ask the company's administrator for whoever has none yet: until then the
   deployment's usual working hours count for them.
6. **Add the company to the phone sync.** Add the company's ERPNext address, the phone sync's
   ERPNext login and the Traccar login of step 2 to the sync's secret in the deployment. From then on every active staff
   record with a login gets a random code in `attendance_device_id` within minutes, and a
   phone in Traccar with that code and the staff record's ID as its name; an unknown phone is
   refused. Traccar holds no person's name. The code lets its holder report places as that
   person, so it appears only in that person's own invitation.
7. **Turn on the round.** Set the company's `timezone` and add the round to `procedures`
   with its advised schedule. It is one of ERPNext's published procedures, which `instrukt
   docs index` lists together with the one that sends the invitations.
8. **Prove it.** An administrator asks the company's agent to invite one person, or to welcome
   everyone, which includes the invitation (`company/procedure/onboarding/person`). The
   connection is proven when that person's phone shows as online in Traccar and the next
   round sends a proposal for a real visit. A location sent outside that person's working
   hours does not show up in Traccar.

### Removing a person or a company

A person whose staff record is marked as left loses their phone's access within minutes. The
phone and its places are deleted a week later. Clearing `attendance_device_id` does the same
for one code and gives the person a new one. For a company, take it out of the phone sync
first, then delete its phones, its calendars with people's working hours and its user, then
the declaration, the secret and the round.

## Outputs

- A Traccar user and a phone address for the company, its token in the company's secrets.
- `mcp.traccar`, the ERPNext `login`, `timezone` and the round in committed `company.yaml`.
- A phone in Traccar and a code in the staff record for each person with a login.

## Recovery

- **The server answers 401.** It takes a token, not a name and password; an expired or
  revoked token is replaced by a new one in the company's secrets.
- **Someone with a staff record and a login gets no code.** The phone sync restarts over and
  over while a company's ERPNext or Traccar refuses it; its log names the refusal. Correct
  that login.
- **A phone is refused or never appears.** Its code differs from the one in the staff record,
  usually because the person got a new one. Invite them again.
- **A person's proposal shows another person's day.** Two phones share one code. Clear it in
  the staff record, wait for the new one and invite the person again.

## See Also

- [company/procedure/onboarding/services/erpnext](erpnext.md)
- https://www.traccar.org/api-reference/
