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
- Once checks, review and publication approvals are complete, land on `main` and delete the merged card branch. Respect branch protection.
- If a gate fails, retain safe changes on the card branch. Report the blocker and link the branch if already published. A board retry requires a fresh Ready event.
- In a Storm board run, the worker handles Git and publication. Use the offline checkout and report the checks; this skill grants no tools or permissions.

```storm-board-workflow
{"base":"main","branch":"card/{number}","target":"main","integrate":"rebase","delete_branch":true}
```
