---
description: Instrukt security officer focus, evidence sources and limits for company isolation, agent inputs, delivery and recovery.
visibility: local
---

# Security Assurance — Spec

## What it is

The project evidence map for `sdlc/procedure/security-officer`. Each row
identifies a claim to examine on the installation or revision in scope.

## Canonical fields

| Claim | Evidence to compare | Limit |
| --- | --- | --- |
| Company information stays within the intended audience | Compare the actual deployment and service identity with `project/instrukt/design/architecture/company-hosting` and `project/instrukt/spec/feature/runner/mcp-access`. Include who requested a delegated action and whose connection performed it. | A home label alone establishes neither guest isolation nor external identity. |
| Outside material stays within its assigned purpose | Trace the intake and its actual recipients against `project/instrukt/spec/feature/screening/untrusted-text-screening` and `project/instrukt/spec/feature/screening/capability-free-calls`. Include the screening endpoint. | A tool-free call still transmits text. Its verdict cannot prove absence of manipulation. |
| Publication preserves privacy | Compare the first recorded input and eventual audience under `project/instrukt/spec/feature/work/github-record`, including held work. Inspect public output without copying private values. | A later correction establishes only the state observed after it. |
| Delivery checks cover the relevant revision | Compare workflow selection and actual execution with current repository settings and integration evidence under `project/instrukt/spec/feature/workflow/integration-gate`. Check who receives advisories between changes. | A required check name alone establishes neither scope nor execution. |
| Stored information and credentials can be protected and recovered | Compare what each store holds with the actual encryption, key custody and recovery evidence under `project/instrukt/spec/feature/work/state-database` and `project/instrukt/spec/feature/configuration/owned-files`. | Protection of credential fields says nothing about other fields, transcripts or independent recovery of keys. |
| Operators can notice loss and recover work | Compare dated restore evidence, backup standing and notification receipt under `project/instrukt/spec/feature/runner/home-backup` and `project/instrukt/spec/feature/runner/anomaly-notification`. | A recorded alert cannot establish delivery. A home restore cannot prove recovery of connected services. |

## Known caveats

Evidence belongs to the assessed environment. A project assessment confers
no access to company records. Assess operator deployments and independently
isolated company environments separately. A published skill outside the local
runtime needs its own evidence of which instructions reach its readers.
