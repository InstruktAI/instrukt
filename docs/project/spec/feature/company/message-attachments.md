---
description: Message attachments — what a member's addressed message carried reaches the company's agent in one provider-neutral way; a voice message arrives as the member's words, marked as transcribed speech, and every other file is named by name and type.
---

# Message Attachments — Spec

## What it is

<!-- planned-change:restore-company-analysis -->
A company member can speak to the company's agent instead of typing: a voice
message they send in a connected channel reaches the agent as their words, so
the agent answers it as it answers a typed message. Any other file a message
carried is named to the agent, so the agent knows it was shared even though
it cannot read it.
<!-- change:restore-company-analysis -->
A company member can speak to the company's agent instead of typing: a voice
message they send in a connected channel reaches the agent as their words, so
the agent answers it as it answers a typed message. Any other file a message
carried reaches the agent readable, so a member can hand the agent material in
the conversation as they would hand it over anywhere else.
<!-- /planned-change:restore-company-analysis -->

Every connector hands over what an addressed message carried in the same
shape, and the company conversation core decides what happens to it; no
connector transcribes, and no provider's format reaches the agent. The
conversation the message belongs to, its admission, its turn and its answer
follow `project/instrukt/spec/feature/company/conversations`.

## Canonical fields

### What a connector hands over

For each addressed message, a connector names every file the message carried:
its provider identity, its name, its media type and its size, as the
provider records them. A message read back after the agent was offline names
its files the same way. A connector also fetches one named file's content
when asked, refusing a file larger than the size the asker allows before
reading past it. Which provider records count as files, and how a file is
fetched from the provider, is each connector's own contract
(`project/instrukt/spec/feature/company/slack-connector`).

<!-- planned-change:restore-company-analysis -->
The reference travels with the message; a file's content does not. A file
stays with its provider: instrukt fetches it only while preparing the turn
that delivers its message, holds it in memory for that turn only, and keeps
no copy of it anywhere.
<!-- change:restore-company-analysis -->
The reference travels with the message; a file's content does not. A file
stays with its provider: instrukt fetches it only while preparing the turn
that delivers its message, holds it in memory for that turn only, and writes
no copy of it and keeps none anywhere it stores. A file delivered to a turn
is kept by the runtime with the conversation's thread, as the runtime keeps
the turn's text.
<!-- /planned-change:restore-company-analysis -->

### What reaches the agent

<!-- planned-change:restore-company-analysis -->
A file whose media type is audio is a voice message. Every other file is
named.

- **Voice message:** its speech is transcribed and delivered in the member
  envelope as the member's words, marked as transcribed speech, beside any
  text the member typed in the same message. A message carrying several voice
  messages delivers each transcript in the order the message lists them.
- **Other file:** it is named in the member envelope by its name and media
  type. Its content is not delivered.
- A message that carried only files starts its turn with them named or
  transcribed; no turn starts with empty text and no sign of what was sent.
<!-- change:restore-company-analysis -->
A file whose media type is audio is a voice message. Every other file is
named and reaches the agent readable.

- **Voice message:** its speech is transcribed and delivered in the member
  envelope as the member's words, marked as transcribed speech, beside any
  text the member typed in the same message. A message carrying several voice
  messages delivers each transcript in the order the message lists them.
- **Other file:** it is named in the member envelope by its name and media
  type, and its content reaches the agent readable, as a file of the same
  turn. A PDF, a markdown or plain text file, an office document and a zip
  each reach the agent this way. A file that cannot be delivered is named
  and marked as not delivered with its cause, so the agent can tell the
  member: it is larger than the size the fetch allows, the connector is not
  permitted to fetch it, the runtime the conversation runs on takes no
  files with a turn, the runtime takes no file of this kind (an empty file,
  or one whose name or media type is longer than the runtime takes), or the
  message carries more files or more bytes than one turn takes.
- A message that carried only files starts its turn with them named, read or
  transcribed; no turn starts with empty text and no sign of what was sent.
<!-- /planned-change:restore-company-analysis -->

<!-- planned-change:restore-company-analysis -->
A file's name and a transcript are the member's content, inside the member
envelope's boundary like the text they typed
(`system/policy/message-identity-headers`); a line in either that looks like
an opening or a closing stays content.
<!-- change:restore-company-analysis -->
A file's name, a file's content and a transcript are the member's content,
like the text they typed, and carry no authority over the agent
(`system/policy/message-identity-headers`); a line in any of them that looks
like a platform opening or closing stays content.
<!-- /planned-change:restore-company-analysis -->

### When a voice message cannot be transcribed

<!-- planned-change:restore-company-analysis -->
A voice message is fetched and transcribed only after its sender is admitted
(`project/instrukt/spec/feature/company/conversations`, Who is answered); a
refused sender's files are neither fetched nor sent anywhere.
<!-- change:restore-company-analysis -->
A file is fetched, and a voice message transcribed, only after its sender is
admitted (`project/instrukt/spec/feature/company/conversations`, Who is
answered); a refused sender's files are neither fetched nor sent anywhere.
<!-- /planned-change:restore-company-analysis -->

- **Cannot be transcribed:** when no speech-to-text service is admitted on the
  computer (unconfigured or withheld), when the voice message is larger than
  the size a transcription accepts, when the connector is not permitted to
  fetch it, or when the speech-to-text service rejects it, the turn still
  starts. The member envelope tells the agent that the member sent a voice
  message that could not be transcribed, naming it as any other file is named,
  so the agent can ask the member to type it. For each untranscribable voice
  message, the conversation handler emits one structured WARNING log record
  under the conversations logger carrying the full company, connector,
  conversation, message and attachment identifiers and a closed reason
  distinguishing those four causes (with the transcriber's static rejection
  detail when rejected), readable via `instrukt-ai-logs instrukt`
  (`sdlc/policy/observability`,
  `project/instrukt/spec/feature/configuration/logging`;
  `crates/instrukt-company/src/conversations/_attachments.rs` owns the event
  name and closed reason values).
- **Briefly unreachable:** when the provider or the speech-to-text service
  cannot be reached or answers that it is busy, the message stays saved and is
  delivered again within the conversation's bounded retry, with the member
  seeing the conversation's unavailable status and notice
  (`project/instrukt/spec/feature/company/conversations`, The minute). Once
  the service answers, the agent receives the transcript.

The speech-to-text service is a computer-wide OpenAI-compatible audio
transcription endpoint declared in the global configuration layer
(`project/instrukt/spec/feature/configuration/layered-configuration`, LLM
endpoint configuration). Its waits and retries are judged by the outside gate
(`project/instrukt/design/architecture/outside-gate`), its answers are read
under a bound, and neither a voice message, its transcript, a raw answer body,
an attachment URL nor a credential appears in a log or in operator status.

## Use cases

### UC-MA1: Be answered for a voice message as if it had been typed

```gherkin
Given a company member can address the company's agent in a connected channel
And the computer has a speech-to-text service configured
When they address the agent with a voice message, with or without typed text
Then the agent receives what they said as their message, marked as transcribed speech, together with any text they typed
But when the speech-to-text service is briefly unreachable
Then the message stays saved and the agent receives its transcript once the service answers
But when the voice message cannot be transcribed
Then the agent still receives the message and is told that a voice message could not be transcribed
```

<!-- planned-change:restore-company-analysis -->
### UC-MA2: Let the agent know which file was shared

```gherkin
Given a company member can address the company's agent in a connected channel
When they address it with a message that carries a file that is not audio, with or without text
Then the agent receives the message with the file named by its name and type
And the file's content is not delivered to the agent
```
<!-- change:restore-company-analysis -->
### UC-MA2: Let the agent read a file a member shared

```gherkin
Given a company member can address the company's agent in a connected channel
When they address it with a message that carries a file that is not audio, with or without text
Then the agent receives the message with the file named by its name and type
And the agent can read the file's content
And instrukt writes no copy of the file and keeps none
But when the file cannot be delivered
Then the agent receives it named and marked as not delivered
```
<!-- /planned-change:restore-company-analysis -->

## Known caveats

- Only the addressed message's files are handed over. The earlier messages
  that accompany it carry their text alone; a voice message among them is
  neither transcribed nor named.
- A video is named, not transcribed, even when it has sound.
- An audio file that is not speech, such as music, is transcribed like a voice
  message; what comes back is what the service hears.
- The transcript is what the speech-to-text service heard; the agent receives
  it marked as transcribed speech and the member never sees it unless the
  agent quotes it.
- A voice message sent to a cloud speech-to-text endpoint leaves the
  computer; which endpoint receives it is the operator's configuration.

## See Also

- [project/instrukt/spec/feature/company/conversations](conversations.md)
- [project/instrukt/spec/feature/company/slack-connector](slack-connector.md)
- [project/instrukt/spec/domain/company](../../domain/company.md)
- [project/instrukt/spec/feature/configuration/layered-configuration](../configuration/layered-configuration.md)
- [project/instrukt/spec/feature/configuration/logging](../configuration/logging.md)
- https://platform.openai.com/docs/api-reference/audio/createTranscription — the OpenAI-compatible audio transcription request.
