---
name: board-craft
description: Turn rough ideas into checkable board cards, check readiness before pickup, and triage a stale or crowded Backlog.
license: MIT
metadata:
  category: engineering
  tags: github, planning, boards
  version: "1.0.0"
---

# Board craft

Use this skill to draft, ready, or clean up cards. Use the `board` skill for commands and roles, and the configured Agent room for the current readiness, review and reporting rules. Read the card thread and its epic before changing a card.

## Write one outcome

- **Goal:** what changes for the person, and why. **What:** the scope and aims; point to existing behavior or name what is new. Don't turn size or time estimates into gates.
- **Done when:** observable outcomes. Say how someone will verify the real flow, including a failure or upgrade path when relevant. A green unit suite alone isn't proof.
- **Skills:** eligible names, not links or paths; select one workflow skill for work that lands. **Risk:** start the first line with `Ordinary` or `Strict` and give the reason. Add the actual **Session** tag.
- **Model:** omit it unless the card needs an override. Every card starts on the orchestrator (Sol by default), which decides whether to delegate and which models to use. To require inline work without subagents, put `agents: none` on its own line under `## Model`. Model pins still use `role: provider/model[:effort]`. Do not add `## Complexity`; older cards still pass lint if otherwise valid, with a note that the value is ignored.

**Bad:** “Fix pickup. Use at most 50 lines. Done when it's better.” No user outcome or test, and the line cap can block working code.

**Good** (example in a board-enabled project):

```markdown
## Goal
Show when pickup is paused so I don't mistake an idle board for a broken worker.

## What
Show the pause state in the existing launch menu. Leave pickup controls unchanged.

## Done when
- [ ] With pickup paused, open the real launch menu and see that pickup is paused.
- [ ] After resuming pickup, reopen the menu and verify the paused indicator is gone.

## Skills
trunk-based-dev, board

## Risk
Ordinary
Display only; no pickup or settings writes.

## Session
board
```

## Ready just in time

Leave drafts in Backlog. When the previous card has landed and this card is next, run `strm board lint <n>`, then verify every readiness check in the project’s board policy against the current code, dependencies, thread and runnable environment. Lint is not readiness. Fold relevant review findings into Done when. If anything fails, leave it in Backlog and name what is missing. Only the next passing card gets Ready, with the evidence in its GO comment; never ready a batch.

## Keep the core and board small

- Put reusable ways of working in skills, user choices in config, and task-specific aims and acceptance in the card. The core supplies mechanics; the card says what result matters, not how to run Git or orchestrate agents.
- After a run, follow the project’s board policy: passing required checks and risk gates are still required; only dangerous or major review blockers stop an otherwise passing push. Record other findings as follow-up cards. Keep failed work on its workflow branch, link it in the REPORT, and resume only on fresh Ready.
- Review the current Backlog, not all open issues. For each unclear or stale card, give its number, evidence and next action: clarify the outcome or proof, name the prerequisite, fold a duplicate into the surviving card, or close confirmed finished or obsolete work. Keep one epic per line of work. Don't change lanes or close cards based on age or title alone.

## Lessons

- No hard size limits in stories; aim small and review in parts rather than losing good work.
- Lead Risk with `Ordinary` or `Strict`; explain why. Candidate changes can still trigger Strict review.
- Test the real flow and the exact candidate; seeing a skill file isn't proof that a session loaded it.
- Keep the core small: choose the workflow skill on the card; retain a failed candidate for repair instead of starting over.
- Organize a line of work as an epic with acceptance criteria as milestones, not many small cards.
- Keep each milestone to one sentence or a few lines that one run can finish and tick.
