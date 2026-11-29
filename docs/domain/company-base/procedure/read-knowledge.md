---
description: Ground work for the company in its own current knowledge and distinguish its reviewed serving home from an authoring checkout.
---

# Read Company Knowledge — Procedure

## Goal

Use the company's documented facts when working for it or answering about it.

## Preconditions

A company knowledge body using the ordinary project source model is available
in this output or its repository.

## Steps

1. Ground the work in the company's own documents. Its repository holds its
   knowledge under `docs/project/`; `docs/project/index.yaml` selects the
   company baseline and the documents available on demand. The shared
   company-base instructions describe working with that knowledge; the
   company's documents supply the company's facts.
2. Find the documents relevant to the request through the company's selection
   and their descriptions, and read the relevant company sources before
   answering or acting. Distinguish documented facts from assumptions and
   return a missing company fact to the person who knows it.
3. When working from a checkout, identify whether it is the serving home or
   an authoring checkout. The home at `~/.instrukt/companies/<slug>/`, where
   `<slug>` is the company's key, serves its agents and stays on the
   repository's reviewed default branch.

## Outputs

Work grounded in the company's current documented knowledge, with any missing
company facts made explicit.

## Recovery

When a source is unavailable or contradicts the company's current account,
name the affected fact and the source needed to resolve it. Keep that
uncertainty visible in the work that depends on it.
