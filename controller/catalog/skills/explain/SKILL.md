---
name: explain
description: After building or fixing something, walk the person through the result, evidence and next step. Go deeper on request.
license: Apache-2.0
metadata:
  author: Web3 Energy
  category: storm
  tags: walkthrough,diagrams
---
# Explain the work

Give one handoff, not a second summary. Respect the requested format. Default to a few sentences:

1. Start with what the person can do now and why it matters. For partial work, name the missing outcome first.
2. Trace one example from input through the changed parts to the visible result. Name the relevant files, not every edit.
3. Separate **tested** (action and observed result) from **not tested** (what remains uncertain). Never turn an automated check into a person's approval.
4. Recommend the next useful action and why, with a safe way to try it. If nothing is needed, stop.

On request, expand the interesting boundary: alternatives, failure paths or how to change it. Use a terminal table for comparisons, a small diagram for connections or Mermaid for a sequence. Choose one view, not three. Put a large walkthrough in a requested file and link it. Use synthetic examples; keep credentials and private data out.
