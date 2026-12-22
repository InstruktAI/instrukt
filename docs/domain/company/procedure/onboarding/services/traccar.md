---
description: Connect a company to the shared Traccar server for automatic hours — a login limited to the company's own phones, one phone address per company, a code per person in their staff record, the round that proposes hours, and removal.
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
- The shared Traccar server runs with its MCP server switched on, and its deployment deletes
  old locations and those of removed phones.
- The company's ERPNext site is connected (`company/procedure/onboarding/services/erpnext`)
  and its people have staff records with their logins.

## Steps

1. **Give the company a phone address.** Phones send to a public HTTPS name of their own per
   company, so a company can move to another server without touching a phone. The name is
   neutral: it is visible to anyone, and never tells which company it serves.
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
       description: Places recorded by people's phones, read by the unattended hours round only. Phones send to https://<phone-address>/.
       login: ${TRACCAR_LOGIN}
   ```

   The declaration carries no `speaker_login`. A conversation with a person therefore cannot
   read anyone's places, administrators included, and only unattended work can
   (`general/principle/agent-boundaries`). The description is where the company's agent
   finds the phone address for an invitation.
4. **Give the company's ERPNext declaration a `login` of its own**, next to its
   `speaker_login: sign-in`: the unattended ERPNext user of that company. The round reads
   staff records, hours, customers, projects and tasks with it.
5. **Give each person a code.** Make a random code of at least 16 characters per person. As
   the company's Traccar user, register a device with that code as `uniqueId` and a neutral
   `name`; an unregistered phone is refused. Write the same code into the person's staff
   record in ERPNext, in `attendance_device_id`. This joins the phone to the person without
   Traccar holding a name. The code lets its holder report places as that person, so it
   appears in no chat, document or log.
6. **Turn on the round.** Set the company's `timezone` and add the round to `procedures`
   with its advised schedule. `instrukt docs index --areas procedure --domain erpnext` lists
   it, together with the procedure that sends the invitations.
7. **Prove it.** An administrator asks the company's agent to invite one person. The
   connection is proven when that person's phone shows as online in Traccar and the next
   round sends a proposal for a real visit.

### Removing a person or a company

Delete the person's device in Traccar and clear the code in the staff record. Traccar itself
keeps the places of a deleted device; the deployment's clean-up removes them. For a company,
delete its devices first, then its user, then the declaration, the secret and the round.

## Outputs

- A Traccar user and a phone address for the company, its token in the company's secrets.
- `mcp.traccar`, the ERPNext `login`, `timezone` and the round in committed `company.yaml`.
- A registered device and a code in the staff record for each person who may join.

## Recovery

- **The server answers 401.** It takes a token, not a name and password; an expired or
  revoked token is replaced by a new one in the company's secrets.
- **A phone is refused or never appears.** Its code is not registered, or differs from the
  one in the invitation. Compare the device's `uniqueId` with the staff record.
- **A person's proposal shows another person's day.** Two staff records or two phones share
  one code. Give each person a new code and invite them again.

## See Also

- [company/procedure/onboarding/services/erpnext](erpnext.md)
- https://www.traccar.org/api-reference/
