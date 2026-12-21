---
name: changelog-writer
description: Turn confirmed product changes into a short update people can understand.
license: MIT
compatibility: Works with a user-provided diff summary, issue list, or release notes.
allowed-tools: Read
metadata:
  author: Web3 Energy
  category: engineering
  tags: changelog,releases,writing
---
# Changelog Writer

## When to use
Use when the user provides verified changes and needs a release-facing changelog entry.

## Steps
1. Identify the release audience and version, if supplied.
2. Group user-visible changes into Added, Changed, Fixed, and Security only when applicable.
3. Describe outcomes in plain language; preserve exact limitations and avoid implying unverified completion.
4. Omit internal implementation detail unless it affects consumers.

## Output
Return a short Markdown entry with clear headings and a fact-check note for missing version/date details.

## Limits
Use only supplied evidence. Never invent a fix, compatibility claim, security impact, version, or availability date. Do not expose secrets or private incident details.

## Example

Before: “Fixed things.”
After: “No confirmed change was supplied, so ask for the details before writing a release note.”

## Check your result
Before responding, check:
- Every release statement is supported by supplied evidence.
- Missing version or date details are called out instead of guessed.

Tell the person which checks passed and what remains uncertain. Never count your own checks as a human report or claim the person reported anything.