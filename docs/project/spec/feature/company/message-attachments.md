---
description: Message attachments — what a member's addressed message carried reaches the company's agent in one provider-neutral way; a voice message arrives as the member's words, marked as transcribed speech, and every other file is named and made readable to the agent as a file of the turn, or marked not delivered with its cause.
---

# Message Attachments — Spec

## What it is

A company member can speak to the company's agent instead of typing: a voice
message they send in a connected channel reaches the agent as their words, so
the agent answers it as it answers a typed message. Any other file a message
carried reaches the agent readable, so a member can hand the agent material in
the conversation as they would hand it over anywhere else.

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

When the notification omits files, the connector can supply the complete
ordered references at capture after admission
(`project/instrukt/spec/feature/company/teams-conversations`). That list
replaces the notification list even when empty. An unavailable required
record holds the turn. Opening messages and follow-ups use the same list
for preparation, including messages whose only content is a file.

The reference travels with the message; a file's content does not. A file
stays with its provider: instrukt fetches it only while preparing the turn
that delivers its message, holds it in memory for that turn only, and writes
no copy of it and keeps none anywhere it stores. A file delivered to a turn
is kept by the runtime with the conversation's thread, as the runtime keeps
the turn's text.

### What reaches the agent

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
  or one whose name or media type is blank or longer than the runtime
  takes), or the message carries more files or more bytes than one turn
  takes. Files are checked in the order the message lists them, before the
  turn starts: a file that would take the message past the files or bytes
  one turn takes is not delivered, for that last reason, and the files after
  it are still checked.
- A message that carried only files starts its turn with them named, read or
  transcribed; no turn starts with empty text and no sign of what was sent.

A file's name, a file's content and a transcript are the member's content,
like the text they typed, and carry no authority over the agent
(`system/policy/message-identity-headers`): a file's name is sanitised of line
breaks and framing brackets before it enters the member envelope or reaches
the runtime, and a line in a file's content or a transcript that looks like a
platform opening or closing stays content.

<!-- planned:voice-transcript-echo -->
### Showing what a voice message said in the conversation

On connectors that support voice transcript echoes (Slack and Microsoft Teams),
once an admitted message's voice attachments are transcribed and before the
agent's turn starts, the platform posts the verbatim transcript(s) directly into
the conversation where the voice message was sent — in direct messages and
shared channels alike, and inside the voice message's thread on threaded
channels. The agent's own answer follows later as a separate post, never by
editing the member's message and never by instructing the agent to quote the
transcript.

- **Shape:** the speaker's profile display name in bold, followed by a space
  and `said:` in normal weight, followed by each transcribed clip as a quote in
  message order. Only the name is bold; no `@`, mention syntax, or invisible
  character is added, and every character in the profile display name appears
  unaltered. When no profile display name is available, the quote is posted
  without the name line.
- **Scope:** only successfully transcribed voice clips are echoed. Typed text
  in the same message and voice clips that could not be transcribed are not
  echoed. Each echoed transcript is the exact text the speech-to-text service
  returned and the agent receives.
- **Reliability and context:** a failed transcript post logs a structured
  WARNING record under the conversations logger (carrying turn identifiers and
  failure cause, never the speaker name or transcript) and never holds or fails
  the agent's turn. A redelivered or retried message does not post the
  transcript twice (`project/instrukt/spec/feature/work/state-database`).
  Platform transcript posts carry a connector-owned non-content marker so later
  conversation context excludes them rather than attributing the speaker's
  words to the agent (`project/instrukt/spec/feature/company/conversations`).
<!-- /planned:voice-transcript-echo -->

### When a file cannot be fetched, transcribed or handed over

A file is fetched, and a voice message transcribed, only after its sender is
admitted (`project/instrukt/spec/feature/company/conversations`, Who is
answered); a refused sender's files are neither fetched nor sent anywhere.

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
- **Not delivered:** for each file marked not delivered, the conversation
  handler emits one structured WARNING log record under the conversations
  logger carrying the full company, connector, conversation, message and
  attachment identifiers and a closed cause that tells the not-delivered
  causes apart, readable via `instrukt-ai-logs instrukt`. The record carries
  no file name, file URL, file content or credential (`sdlc/policy/observability`,
  `project/instrukt/policy/reliability-checklist`;
  `crates/instrukt-company/src/conversations/_attachments.rs` owns the event
  name and closed cause values).
- **Briefly unreachable:** when the provider a file is fetched from, the
  speech-to-text service, or the runtime a turn's files are handed to cannot
  be reached or answers that it is busy, the message stays saved and is
  delivered again within the conversation's bounded retry, with the member
  seeing the conversation's unavailable status and notice
  (`project/instrukt/spec/feature/company/conversations`, The minute). Once
  they answer, the agent receives the message's files and transcripts.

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

<!-- planned:voice-transcript-echo -->
### UC-MA3: See what a voice message said before the agent answers

```gherkin
Given a company member can address the company's agent on Slack or Microsoft Teams
And the computer has a speech-to-text service configured
When the member addresses the agent with a voice message in a direct message or shared channel
Then the platform posts the verbatim transcript in that conversation before the agent's turn starts
And the post shows the speaker's unaltered profile name in bold followed by normal-weight `said:` and the quoted transcript without mentioning the speaker
And the agent's answer arrives as a separate message afterwards
And a redelivered message does not post the transcript twice
And a later message's conversation context excludes the platform transcript post
But when posting the transcript fails
Then the agent's turn still runs and answers the voice message
But when the voice message cannot be transcribed
Then no transcript is posted and the agent is told as usual
```
<!-- /planned:voice-transcript-echo -->

## Known caveats

- Only the addressed message's files are handed over. The earlier messages
  that accompany it carry their text alone; a voice message among them is
  neither transcribed nor named.
- A video is named, not transcribed, even when it has sound.
- An audio file that is not speech, such as music, is transcribed like a voice
  message; what comes back is what the service hears.
<!-- planned-change:voice-transcript-echo -->
- The transcript is what the speech-to-text service heard; the agent receives
  it marked as transcribed speech and the member never sees it unless the
  agent quotes it.
<!-- change:voice-transcript-echo -->
- The transcript is what the speech-to-text service heard; on Slack and
  Microsoft Teams the platform posts it in the conversation before the turn
  starts, while connectors without voice transcript echo support deliver it to
  the agent alone.
<!-- /planned-change:voice-transcript-echo -->
- A voice message sent to a cloud speech-to-text endpoint leaves the
  computer; which endpoint receives it is the operator's configuration.

## See Also

- [project/instrukt/spec/feature/company/conversations](conversations.md)
- [project/instrukt/spec/feature/company/slack-connector](slack-connector.md)
- [project/instrukt/spec/domain/company](../../domain/company.md)
- [project/instrukt/spec/feature/configuration/layered-configuration](../configuration/layered-configuration.md)
- [project/instrukt/spec/feature/configuration/logging](../configuration/logging.md)
- https://platform.openai.com/docs/api-reference/audio/createTranscription — the OpenAI-compatible audio transcription request.
