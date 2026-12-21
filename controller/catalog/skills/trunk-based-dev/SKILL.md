---
name: trunk-based-dev
description: Land small, checked board changes on main using a short-lived card branch.
license: Apache-2.0
metadata:
  category: engineering
  tags: git, workflow
  version: "1.0.0"
---

# Trunk-based development

- Start `card/<number>` from `main`. Keep changes and commits small.
- Rebase onto the latest `main`. Run the repository and card's required checks on the rebased change and follow the card's risk and review rules.
- Land on `main` as soon as those gates pass. Delete the card branch once the change lands.
- If a gate fails or the change can't land, keep the safe work on the pushed card branch, link it in the Blocked REPORT, and stop. A fresh Ready event is required to resume.
- In a Storm board run, the worker handles Git and publication. Use the offline checkout and report the checks; this skill grants no tools or permissions.

```storm-board-workflow
{"base":"main","branch":"card/{number}","target":"main","integrate":"rebase","delete_branch":true}
```
