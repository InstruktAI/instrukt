---
description: Use an optional Google Workspace Studio flow to route incoming Gmail messages and their saved Drive attachments to a company procedure.
visibility: local
---

# Google Workspace Studio mail intake — Procedure

## Required reads

- [company/procedure/onboarding/services/overview](overview.md)

## Goal

For a route agreed under `company/procedure/onboarding/document-intake`,
the receiving agent can open the exact Gmail message and its saved files
using the company's Google services.

## Preconditions

Use the operator path for credentials and inbound settings. Prepare the
account, selected mail, storage audience and test boundary with the company
owner. Follow `company/procedure/onboarding/services/google-workspace` for
Gmail and Drive. Confirm the account actually receives the routed mail and
can save into the intended folder. Verify the receiving procedure can
read the same message and files.

## Steps

<!-- planned-change:webhook-verification-at-consumer -->

1. **Prepare the destination.** Use `instrukt config schema` to check the
   company's inbound source and procedure declarations. Have the operator
   configure a separate HTTPS bearer webhook with a fixed event type for
   this route. The operator uses `instrukt secrets generate` for a new
   secret at ingress and `instrukt config patch` for the reference.
   Follow `company/procedure/onboarding/service-connection` for the reviewed
   configuration path. Resume once the endpoint is served. Keep the token
   in protected settings under `system/policy/information-boundaries`.

<!-- change:webhook-verification-at-consumer -->

1. **Prepare the destination.** Use `instrukt config schema` to check the
   company's inbound source and procedure declarations. Have the operator
   configure a separate HTTPS bearer webhook with a fixed event type for
   this route. The operator uses `instrukt secrets generate` for a new
   secret and `instrukt config patch` for the reference, both in the
   company's home on the computer that serves it. The computer that
   receives internet traffic needs nothing for this route.
   Follow `company/procedure/onboarding/service-connection` for the reviewed
   configuration path. Resume once the endpoint is served. Keep the token
   in protected settings under `system/policy/information-boundaries`.

<!-- /planned-change:webhook-verification-at-consumer -->

2. **Check Studio access.** If Studio asks for
   [Workspace smart features](https://support.google.com/workspace-studio/answer/16666382),
   explain the account-level personalization choice to its owner. Resume
   when the owner enables the required setting and the editor opens. Leave
   unrelated personalization choices to the owner.
   Prepare the destination for the Workspace
   administrator. Check [webhook access and URL restrictions](https://knowledge.workspace.google.com/admin/studio/allow-or-block-send-a-webhook)
   and [approvals](https://knowledge.workspace.google.com/admin/studio/require-user-approval-for-external-studio-flows)
   for the account running the flow. Resume when a sample can save and
   notify under the agreed policy. A prompt on each run means the route
   still needs a person. Return any change of exposure to the owner.
3. **Select incoming mail.** Reuse the Gmail filter that applies the route's
   label on arrival or set it up from the agreed criteria. In the account's
   [Studio flow](https://studio.workspace.google.com/), choose the incoming
   email starter for specific messages and select that label. Check whether
   replies should qualify. Test with newly delivered mail.
   [Google's label trigger guidance](https://workspaceupdates.googleblog.com/2026/12/more-control-over-workspace-studio-flows-with-per-step-approvals-custom-Gmail-label-triggers-and-webhook-headers.html)
   distinguishes arrival from later manual labeling.
4. **Save the evidence.** For attachment routes use the
   [folder and attachment steps](https://support.google.com/workspace-studio/table/17176961?hl=en).
   Use a separate folder per message in the approved location. Check the
   starter's stable message identifier is available for naming. Pass the
   created folder's reference into the save step and select the attachment
   list. Verify the actual outputs with the account holder if the editor
   requires them. Resume when the message and storage references resolve
   unambiguously. Treat links in a message separately from attachments.
5. **Notify after storage succeeds.** Configure
   [Send a webhook](https://support.google.com/workspace-studio/answer/16521900?hl=en)
   to POST to the exact endpoint. In Show more, use the JSON content type
   and have the operator enter the dedicated bearer value in the
   Authorization header through the protected setup surface. Check who
   can view the headers on approval cards before testing. Put the agreed
   source and storage references into a JSON object using the available
   output variables. Keep sender-controlled prose, file bytes and
   credentials out of the payload. Verify that a real flow run produces
   valid JSON, preserves those references and reaches the selected procedure.
6. **Return to the common proof** in
   `company/procedure/onboarding/document-intake`. Include a message from
   outside the organization when suppliers or customers are in scope.
   Confirm the agent can retrieve the exact message and read each saved
   attachment using Gmail and Drive respectively. Check the flow activity
   for approvals and failed steps before reporting automatic operation.

## Outputs

Report which filters, flow steps, references and access checks were
demonstrated. Identify any unverified mapping or remaining manual step.

## Recovery

If an identifier is missing or ambiguous, preserve the message and keep
delivery paused until the same sample can be matched without guessing.
Compare the stored files with the message's attachments after a partial
save. For failed notification, check Studio activity and the receiving
procedure before replaying. Have the operator verify a rejected
credential and the destination. For a planned rotation, verify the new
value before retiring the previous one. On suspected disclosure, stop
delivery and apply `system/policy/information-boundaries`.
