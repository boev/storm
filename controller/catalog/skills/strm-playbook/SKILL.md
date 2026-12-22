---
name: strm-playbook
description: Set up a Storm board, write and check cards, choose a workflow, run a card and review its result.
license: Apache-2.0
metadata:
  category: storm
  tags: boards, workflow, planning
  version: "2.0.0"
---

# Using a Storm board

A card is one GitHub issue holding one story. A story with several tasks stays on that one card, as an epic with a checklist.

A board is optional. For a single local task, start `strm ai` without connecting GitHub.

## Connect only when requested

Use the [reviewed setup flow](../strm-setup/SKILL.md). Confirm the private `owner/repo`, exact GitHub Project title and whether to join or create it. Check `.strm/team.yml` on the default branch for that project and the signed-in member. Never create or overwrite the team file as a side effect.

Add `--want 'board:OWNER/REPO' --want 'project:PROJECT TITLE' --want board-mode:join` to the setup plan. Use `board-mode:create` only for a new project the owner requested. Label adoption is a separate choice. Review the proposed GitHub writes and get approval before applying. Verify with `strm board verify` and `strm board status`. Leave pickup paused. If creation was interrupted, check GitHub before retrying.

## A workflow to adapt

One example: a person selects the next **Ready** card from **Backlog**. A builder claims it (**Running**), runs the required checks and reports evidence (**Review**). A reviewer checks the actual result and either requests a fix or closes it (**Done**). Missing decisions go to **Blocked**. Use the project's configured lane mapping and review rules, not assumed label spellings or account names.

Agree on reviewers, acceptance evidence and checks with the project owner. Keep decisions on the card. Use a shared discussion issue only if the project has one. Keep secrets out of both. If a preference conflicts with an enforced check, report the conflict rather than bypassing it.

## Example card

```markdown
## Goal
Let readers find the right guide from a search result.

## What
Show the guide title and section beside each match. Keep the ranking unchanged.

## Done when
- [ ] A search matching two guides shows the correct title and section for both.
- [ ] A query with no matches shows the empty state and no stale rows.

## Skills
trunk-based-dev

## Not now
Changes to saved documents or search ranking.
```

Replace the example with one observable outcome. Keep drafts in Backlog. Identify sensitive or irreversible actions and get the required approvals separately. Choose skills by exact installed name; no paths or URLs. Storm adds the board and autonomous execution instructions. The example uses `trunk-based-dev` to land on `main`; for ordinary cards select a different eligible workflow instead if the project uses one. Use only one landing workflow. For an epic, add the `epic` label and list unchecked milestones under `## Journey`; the worker uses the trunk workflow and takes the first unfinished milestone. For more work after review, add milestones to the same card and apply Ready again.

## From draft to review

1. Read the issue, discussion and any parent epic. Run `strm board lint 42` with the real issue number. Check dependencies, permissions, assignment and runnable acceptance steps separately. Lint doesn't approve work.
2. When authorized, `strm ai 42` opens that card and moves it to Running. `strm board tick` can claim and execute the next eligible card. Don't run either just to inspect a board.
3. For each acceptance item report what was tried and what was observed, plus checks, decisions and open risks. During a worker run, leave Git publication to the worker.
4. On failure, identify the blocker and link the retained branch if available. After two failed runs on a card or milestone, the repository owner must be on the team and post a comment with `Approve retry` as its entire first line. A trusted team member must then reapply Ready. If the owner cannot post, resolve the work manually. Do not duplicate the card to bypass a block.
