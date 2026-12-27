---
name: strm-playbook
description: Connect a Storm board, or decide whether one is needed, and run a first card.
license: Apache-2.0
metadata:
  category: storm
  tags: boards, workflow, planning
  version: "2.1.0"
---

# Using a Storm board

A board is optional. For a single local task, start `strm ai` without connecting GitHub.

A **card** is one GitHub issue holding one story. Once a board is connected, Storm adds the `board` skill. It covers writing cards, lanes, epics, review and retries. Follow it instead of repeating its rules here.

## Connect only when requested

1. Use the [reviewed setup flow](../strm-setup/SKILL.md). Confirm the private `owner/repo`, the exact GitHub Project title and whether to join or create it.
2. Check `.strm/team.yml` on the default branch for that project and the signed-in member. Never create or overwrite the team file as a side effect.
3. Add `--want 'board:OWNER/REPO' --want 'project:PROJECT TITLE' --want board-mode:join` to the setup plan. Use `board-mode:create` only for a new project the owner requested. Label adoption is a separate choice.
4. Review the proposed GitHub writes and get approval before applying. If creation was interrupted, check GitHub before retrying.
5. Verify with `strm board verify` and `strm board status`. Leave pickup paused until the owner asks for it.

## Run a first card

1. Write the card with one observable outcome under `## Goal`, `## What` and `## Done when`. Name one landing workflow under `## Skills`, such as `trunk-based-dev`.
2. Run `strm board lint 42` with the real issue number. Lint checks the form; it doesn't approve the work.
3. When authorized, `strm ai 42` opens the card and moves it to Running. `strm board tick` claims and runs the next eligible card. Don't run either just to inspect a board.
4. Report what was tried and observed for each acceptance item, then ask for review.
