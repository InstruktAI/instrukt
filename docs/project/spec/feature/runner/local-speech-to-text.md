---
description: On a macOS computer serving company conversations, installation provides, checks and repairs a local speech-to-text service and points the computer's transcription setting at it; Linux computers and company guests use a declared remote endpoint.
delivered_by: [local-transcription-server]
---
# Local Speech-to-Text — Spec

## What it is

A company member's voice message is transcribed by the computer-wide
speech-to-text service the global configuration names
(`project/instrukt/spec/feature/company/message-attachments`). On a macOS
computer that serves company conversations, `instrukt install` provides that
service itself: a free, local speech-to-text server and its model, kept
running, checked and repaired the way installation keeps the local NATS
server (`project/instrukt/spec/feature/runner/module-installation`), so voice
messages are transcribed on the computer without a paid cloud endpoint and
without leaving it. Linux computers, company guests included, get no local
service: their operator declares a remote OpenAI-compatible endpoint.

## Canonical fields

### Demand

A macOS computer holding a company home that declares a connector demands the
local speech-to-text service, unless the operator has declared their own
`llm.transcription` (Ownership, below). Transcribing company voice messages is
the service's only use, so a computer without a declared connector places none.
On Linux there is no demand: a company guest's loopback is the guest's own, and
a Linux host has no service installation keeps, so `llm.transcription` there
names a remote endpoint the operator declares
(`project/instrukt/spec/feature/configuration/layered-configuration`). An
unfiltered `install` or `install --check`, or one filtered to
`--module conversations`, converges or checks it.

### Ownership

The service is installation's own when installation chose the computer's
transcription setting: with no `llm.transcription` declared, installation
writes the global layer's entry naming the local service and marks it as its
own, and that mark keeps the service installation's on every later install, a
home restored from backup included. An `llm.transcription` the operator
declared without that mark is theirs and is kept unchanged. While it is in
place, installation neither places, withdraws nor calls a local speech-to-text
service, so a speech server the operator runs keeps running whatever its name.
The installation report names which of the two holds. An operator hands the
service to installation by removing their declaration: the next install writes
installation's entry and keeps the service, reusing a matching model already on
the computer. A speech server under a name that is not instrukt's own stays as
it is (`project/instrukt/spec/feature/runner/module-installation`, Withdrawal
and ownership).

### Service

- **Reach.** The service listens on the loopback address only, needs no
  credential and answers the OpenAI-compatible audio transcription request the
  company client sends. A voice message sent to it does not leave the computer.
- **Speech.** It detects the spoken language itself and transcribes
  multilingual speech; the model the computer's transcription setting names is
  informational to it.
- **Audio.** It accepts the audio formats connectors hand over, including the
  compressed `audio/mp4` voice messages a chat provider records, converting them
  itself before transcription.
- **Server program.** A server program already on the computer at a supported
  version is used as it is; otherwise installation obtains it. When it cannot,
  that is an unmet prerequisite with its door. `install --check` installs
  nothing and reports a missing program as unmet.
- **Model.** Installation owns which model the service runs and its expected
  checksum. A model file already present where installation keeps it is reused
  when it matches; otherwise installation downloads it and refuses one whose
  checksum does not match. The computer holds one copy. A failed download or a
  mismatched model is an unmet prerequisite with its door; `install --check`
  downloads nothing and reports a missing or mismatched model as unmet.
- **Supervision.** The service runs as an owned native unit under instrukt's own
  name for this home, the same kind of unit as the runner service: started at
  login, restarted when it exits, independent of the runner. Its working and
  temporary files live in a directory instrukt owns and can write. Installation
  writes its definition whole on every install.
- **Health.** Installation counts the service as met only once it answers a
  transcription request on its address, waiting a bounded time; `install
  --check` asks once and changes nothing. Another program answering at the
  service's address is an unmet finding with its door.

### Withdrawal

When the last declared connector is gone, read completely, and no operator
declaration of `llm.transcription` is in place, the next unfiltered `install`
withdraws the owned unit. The model, the server program and installation's
`llm.transcription` entry stay, so a connector declared again reuses them.
While an operator declaration is in place the owned unit keeps running, even
after the last connector goes; once the declaration is removed, the next
install keeps the service again or withdraws it, as the connectors decide.

## Use cases

### UC-LS1: Have voice messages transcribed on the computer without configuring a service

```gherkin
Given an operator's macOS computer holds a company home that declares a connector
And no speech-to-text service is declared on the computer
When the operator installs
Then a local speech-to-text service runs on the computer, answers transcription requests on its loopback address only, and the computer's transcription setting names it
And after the computer restarts the service is running again without anyone starting it
But when the server program or the model cannot be placed, or the computer has no service manager that can keep it running
Then installation reports that prerequisite with its door and claims no success
When the operator removes the last connector and installs again
Then the service is withdrawn and its model stays on the computer
```

### UC-LS2: See and repair a local speech-to-text service that stopped working

```gherkin
Given installation provides the local speech-to-text service on the computer
And the service has stopped, or its model is missing or no longer matches
When the operator checks the installation
Then the check reports the service unmet naming instrukt install, exits nonzero and changes nothing
When the operator installs
Then the service is repaired and answers transcription requests again
```

### UC-LS3: Keep the speech-to-text service the operator chose

```gherkin
Given an operator's macOS computer holds a company home that declares a connector
And the operator has declared their own speech-to-text service for the computer
When the operator installs
Then no local speech-to-text service is placed or withdrawn, the operator's declaration is unchanged, and a speech server the operator runs keeps running
When the operator removes their declaration and installs again
Then installation keeps the local speech-to-text service and the computer's transcription setting names it, reusing a matching model already on the computer
```

## Known caveats

- On Linux computers and in company guests a voice message goes to the remote
  endpoint the operator declares and leaves the computer
  (`project/instrukt/spec/feature/company/message-attachments`).
- Transcription speed was verified on Apple Silicon only.

## See Also

- [project/instrukt/spec/feature/runner/module-installation](module-installation.md)
- [project/instrukt/spec/feature/company/message-attachments](../company/message-attachments.md)
- [project/instrukt/spec/feature/configuration/layered-configuration](../configuration/layered-configuration.md)
- [project/instrukt/adr/0005-per-company-linux-guest-isolation](../../../adr/0005-per-company-linux-guest-isolation.md)
