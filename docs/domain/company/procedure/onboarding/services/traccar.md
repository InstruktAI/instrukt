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
  addresses itself, deletes old locations and those of removed phones, and runs the phone
  sync of step 5.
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

   The declaration carries no `speaker_login`, so a conversation with the company's agent
   cannot read anyone's places, for administrators either. The company's own routines can
   (`general/principle/agent-boundaries`), the hours round and any other one the company turns
   on. A routine someone wants to add there is a change to the company's configuration, and
   its review is where it is decided whether that routine may work with people's places.
4. **Create two unattended users in the company's ERPNext.** One is the user the company's
   routines work under. For the hours round it reads staff records, hours, absences,
   customers, projects and tasks. It becomes the `login` of the company's ERPNext
   declaration, next to `speaker_login: sign-in`, and holds no role that reads or changes
   phone codes, so no `HR User`. The other belongs to the phone sync, which writes the codes: it
   holds `HR User`, and its key exists only in the sync's secret. The company's agent and its
   routines therefore never hold a login that can read or change a phone code.
5. **Add the company to the phone sync.** Add the company's ERPNext address, the phone sync's
   ERPNext login and the Traccar login of step 2 to the sync's secret in the deployment. From then on every active staff
   record with a login gets a random code in `attendance_device_id` within minutes, and a
   phone in Traccar with that code and the staff record's ID as its name; an unknown phone is
   refused. Traccar holds no person's name. The code lets its holder report places as that
   person, so it appears only in that person's own invitation.
6. **Turn on the round.** Set the company's `timezone` and add the round to `procedures`
   with its advised schedule. It is one of ERPNext's published procedures, which `instrukt
   docs index` lists together with the one that sends the invitations.
7. **Prove it.** An administrator asks the company's agent to invite one person, or to welcome
   everyone, which includes the invitation (`company/procedure/onboarding/person`). The
   connection is proven when that person's phone shows as online in Traccar and the next
   round sends a proposal for a real visit.

### Removing a person or a company

A person whose staff record is marked as left loses their phone's access within minutes. The
phone and its places are deleted a week later. Clearing `attendance_device_id` does the same
for one code and gives the person a new one. For a company, take it out of the phone sync
first, then delete its phones and its user, then the declaration, the secret and the round.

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
