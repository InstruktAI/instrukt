---
description: Where a company's own files live — one top folder for each group that may open them, public files included — how they are linked, and which files the agent hands to whom.
visibility: internal
---

# Company File Storage — Policy

## Required reads

- [general/principle/artifact-preservation](../../general/principle/artifact-preservation.md)

## Rules

### The folders

- **The top folder decides who can open a file.** The company's storage has one top folder
  for each audience, and access is granted there. The default is three: `Management` for
  the people who decide, `Operations` for the people who carry out the work, and `Public`
  for anyone, to view only.
- **The company's own layout comes first.** Where a company already has a working
  structure, keep it and establish which of its folders each audience can open.
- **The outcome is recorded.** The company's knowledge names its storage, its top folders
  and who can open each, also when it follows the default. Where nothing is recorded,
  settle it with an administrator of the company before the first file is stored.

### Storing a file

- **A file that already has a place stays there.** A new one goes to `Management`, unless
  it is meant for the people who carry out the work.
- **Use the place people would look.** Within the right audience, file by
  business purpose in the company's existing structure. Keep recognizable
  names, formats and edition information. For example, put a machine manual
  with the equipment it describes. Before reporting a file preserved, verify
  the intended edition is retrievable and check who can open it. If you
  cannot establish either, report what remains unverified to the owner.
- **A file becomes public on the company's word.** It goes to `Public` when an owner or
  administrator of the company says so, or when the company already publishes it itself.

### Linking to a file

- **One original, and links to it.** A public file lives in `Public`, and the other
  folders link to it there. A link opens nothing: access is decided where the file itself
  is, so a link in `Public` to a file elsewhere stays closed to an outsider.
- **Folders are shared, files are not.** Making one file public inside a restricted folder
  leaves nobody able to tell from the folder what is private.
- **A copy is for an original that has to stay private.** The company's knowledge then
  names the original, so that a change to it also reaches the copy.
- **Distinguish editions.** Keep a durable reference to the edition used
  as evidence. A link that always opens the latest revision may serve readers
  but cannot identify a previous edition on its own. On a move or replacement,
  update the links used for distribution without losing the source history.

### Handing out a file

- **Answer the actual request.** For information, use current company knowledge.
  Generate a fresh rendering when that suffices. For work people will reuse,
  apply `general/principle/artifact-preservation` and record in the relevant
  company knowledge which edition to use, its audience and who maintains it.
  For an official document, give the authorized edition. If its contents conflict
  with current knowledge, flag that to the owner before distributing it as
  current. Include any printed copies that may need replacing.

- **Colleagues get the link**, and their own login decides whether it opens.
- **Outsiders get links to files in `Public`.** Company knowledge written for outsiders
  links to files there too, and names no other location.
- **Withdrawing a file.** Move it out of `Public`, end any sharing set on the file itself,
  and correct the knowledge that links to it. What was already downloaded stays with
  whoever has it, and the person who asks for the withdrawal hears that.

## Rationale

Whoever stores or hands out a file has to know who will be able to open it. When the
folder alone answers that, a person and an agent both see it at a glance, and moving a
file is all it takes to change it. Sharing set on single files is invisible from the
folder and can travel along when a file moves, which is how private material becomes
public without anyone deciding it.

The split is made before the first file is stored, also in a company of one person,
because a structure that grew without it has to be taken apart before any part of it can
be shared.

## Scope

Every agent that stores, links to or hands out a company's files, in any document storage.

## Enforcement

Reviewers of company knowledge look for the recorded storage, and check that knowledge
written for outsiders links to public files alone.

## Exceptions

A company administrator can have one customer's or project's folder shared with that party.

## See Also

- [general/policy/artifact-scope](../../general/policy/artifact-scope.md)
- [company/procedure/ingestion](../procedure/ingestion.md)
