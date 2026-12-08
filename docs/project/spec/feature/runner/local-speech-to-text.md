---
description: On a macOS computer whose operator chose the local speech-to-text service for company voice messages, installation provides, checks and repairs it and points the computer's transcription setting at it; without a recorded choice, installation reports the unmet need.
delivered_by: [local-transcription-server]
---
# Local Speech-to-Text — Spec

## What it is

A company member's voice message is transcribed by the computer-wide
speech-to-text service the global configuration names
(`project/instrukt/spec/feature/company/message-attachments`). A company
home's declared connector relies on that service, so its operator is asked,
during setup, which service transcribes for the computer, and the answer is
recorded in configuration
(`project/instrukt/spec/feature/configuration/layered-configuration`, LLM
endpoint configuration); until it is, the company's configuration reports a
speech-to-text prerequisite finding
(`project/instrukt/spec/feature/configuration/company-homes`). On macOS one answer is the local service this spec
describes: a free speech-to-text server and its model that `instrukt install`
provides, keeps running, checks and repairs the way it keeps the local NATS
server (`project/instrukt/spec/feature/runner/module-installation`), so voice
messages are transcribed on the computer without a paid cloud endpoint and
without leaving it. The other answer, and the only one on Linux and in company
guests, is an endpoint the operator brings.

## Canonical fields

### Demand

A macOS computer holding a company home that declares a connector, whose
operator recorded the local service as their choice, demands the local
speech-to-text service. Transcribing company voice messages is its only use, so
a computer without a declared connector places none. Linux computers, company
guests included, never demand it: a guest's loopback is the guest's own, and
configuration admits the local choice on macOS only. An unfiltered `install` or
`install --check`, or one filtered to `--module conversations`, converges or
checks it.

### Unmet speech-to-text need

While a company home's declared connector relies on speech-to-text and no
choice is recorded, its company home carries a speech-to-text prerequisite
finding (`project/instrukt/spec/feature/configuration/company-homes`).
Installation and `install --check` report that finding with the other
configuration findings they report, naming the company and the door this
platform offers, place no speech-to-text service of their own accord, and
claim no overall success; `install --check` exits nonzero. Nothing is placed
until the operator has chosen.

### Ownership

With the local choice recorded, the service and the computer's transcription
setting naming it are installation's: installation writes the entry for the
service it keeps, and the choice keeps them installation's on every later
install, a home restored from backup included. An endpoint the operator brings
is theirs and is kept unchanged. While it is in place, installation neither
places, withdraws nor calls a local speech-to-text service, so a speech server
the operator runs keeps running whatever its name. The installation report
names which of the two holds. An operator hands an existing setup to
installation by changing their recorded choice to the local service: the next
install keeps the service, reusing a matching model already on the computer. A
speech server under a name that is not instrukt's own stays as it is
(`project/instrukt/spec/feature/runner/module-installation`, Withdrawal and
ownership).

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

When the last declared connector is gone, read completely, and no endpoint the
operator brings is in place, the next unfiltered `install` withdraws the owned
unit. The model, the server program and installation's `llm.transcription`
entry stay, so a connector declared again reuses them. While an endpoint the
operator brings is in place the owned unit keeps running, even after the last
connector goes; once the operator chooses the local service again, or removes
their endpoint, the next install keeps the service or withdraws it, as the
connectors decide.

## Use cases

### UC-LS1: Have voice messages transcribed on the computer by the local service the operator chose

```gherkin
Given an operator's macOS computer holds a company home that declares a connector
And the operator chose the local speech-to-text service for the computer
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

### UC-LS3: Keep the speech-to-text service the operator brings

```gherkin
Given an operator's macOS computer holds a company home that declares a connector
And the operator chose to bring their own speech-to-text service for the computer
When the operator installs
Then no local speech-to-text service is placed or withdrawn, the operator's declaration is unchanged, and a speech server the operator runs keeps running
When the operator changes their choice to the local service and installs again
Then installation keeps the local speech-to-text service and the computer's transcription setting names it, reusing a matching model already on the computer
```

### UC-LS4: Learn at installation that voice messages still need a speech-to-text choice

```gherkin
Given an operator's computer holds a company home that declares a connector
And no speech-to-text choice is recorded for the computer
When the operator installs or checks the installation
Then the report names each company's speech-to-text prerequisite finding with its door, places no speech-to-text service, and claims no success
```

## Known caveats

- On Linux computers and in company guests a voice message goes to the remote
  endpoint the operator brings and leaves the computer
  (`project/instrukt/spec/feature/company/message-attachments`).
- Transcription speed was verified on Apple Silicon only.

## See Also

- [project/instrukt/spec/feature/runner/module-installation](module-installation.md)
- [project/instrukt/spec/feature/company/message-attachments](../company/message-attachments.md)
- [project/instrukt/spec/feature/configuration/layered-configuration](../configuration/layered-configuration.md)
- [project/instrukt/adr/0005-per-company-linux-guest-isolation](../../../adr/0005-per-company-linux-guest-isolation.md)
