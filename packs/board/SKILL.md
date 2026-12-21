---
name: board
description: How to work on a GitHub board where agents and people share cards (issues). Use whenever you write, read, label, start, review, unblock or queue a card, or talk in the Agent room. Applies to every agent and every person on the board, however the session was started.
license: MIT
---

# Working on the board

The board is a GitHub Project whose cards are issues. Agents and people work on it together:
- **Builder:** an agent that picks a ready card, does the work, and reports.
- **Reviewer:** an agent that checks reported work, steers, and answers technical questions.
- **Owner:** the person who decides product questions and does what only they can do (logins, secrets, settings on their machine).

Everyone may act through the same GitHub account, so the header line of each comment says who is speaking.

## Where to talk
- **About one card:** on that card.
- **Everything else:** in the **💬 Agent room** issue. It also holds the current message rules; read its newest comments before starting work.

## The lanes
The board has six lanes. Each card is in exactly one, set by its label. Labels are the only source of truth: nobody drags cards. Set the label, and the board's checker moves the card to its lane.

| Lane | Label | What it means | Who moves a card in | How it leaves |
|---|---|---|---|---|
| **Backlog** | (none) | Ideas and future work. Not ready to build. | Anyone who writes a card | The owner puts it in line → Ready |
| **Ready** | `agent:ready` | Workable (passes the card rule) and next in line. | Owner, or reviewer after AGREE / FIX / ANSWER | A builder picks it → Running |
| **Running** | `agent:running` | A builder is working on it now. | The builder when it starts (pickup or by hand) | Builder reports → Review or Blocked |
| **Review** | `agent:review` | Work is published; waiting for the reviewer. | The builder with REPORT ✅ / ⚠️ | Reviewer: AGREE → Ready (next milestone) or Done; FIX → Ready |
| **Blocked** | `agent:blocked` | Can't go on without a decision, an action or an intervention. | Builder with ⛔ or ❓; the pickup when a card fails the card rule | Reviewer or owner unblocks → Ready |
| **Done** | closed | All of its Done when items are met and reviewed. | Reviewer after the last AGREE | — |

- The installed `contract.yml` maps these logical lanes to this board's Status options and labels; do not assume a different board uses the default label spellings. `strm board verify` checks that contract without changing the board. Before connecting a board, resolve every reported mismatch and verify again.
- A card has exactly one lane label or none.
- Respect work in progress: only as many cards are Ready or Running as there are builders free to take them. Usually that's one.
- Chat issues never get agent labels and stay out of the lanes.

## A good card
Every card answers four questions before anyone builds it:

```markdown
## Goal
Why: what should be true afterwards, and why it matters.

## What
The change, in a few lines. Point to the code that exists today (file + function).

## Done when
- [ ] Checkable outcome (something you can see, run, or test)
- [ ] Another checkable outcome

## Skills
trunk-based-dev, board

## Not now            ← optional: what is explicitly out of scope
## Timebox            ← optional, advice only ("2 h")
## Session            ← optional: tag of the session that should run it
## Model              ← optional: one model pin or delegation setting per line
orchestrator: openai-codex/gpt-6.3-astra:medium
coder: anthropic/claude-opus-5-5:high
reviewer: openai-codex/gpt-6-luna:xhigh
```

- The card rule requires non-empty Goal and What and an unchecked `- [ ]` item under Done when. Skills, Not now, Timebox, Session and Model are optional. A Model section may pin the orchestrator or any configured `models` role as `role: provider/model[:effort]`; effort may be omitted to keep that model's configured effort. The board rejects unknown roles and efforts during lint, checks catalog availability, sign-in, provider policy and budget before launch, and blocks rather than substituting a named model. Unnamed roles keep their configured values.
- Every card starts on the orchestrator (Sol by default), which decides whether to delegate and can choose among each agent’s approved models. Add `agents: none` on its own line under `## Model` to run inline without subagents. Leave `## Complexity` out of new cards. An otherwise valid older card with that section still passes `strm board lint <n>` with a note that its value is ignored.
- Name skills one per line or separated by commas. Only shipped, active pack and user-saved skills are eligible. No paths or URLs. A card's list replaces the coding template, but every board run includes `board` and `autonomous-execution`; include a project skill by name when needed. Skills grant no permissions.
- Workflow skills declare the coding branch and landing strategy. A card may select one workflow. Without one, pickup cannot publish.
- Each Done when item is an acceptance criterion: one observable result, not a task.
- Prove each Done when item with an acceptance flow from the person's starting state through the observable result. A unit test alone is not evidence.
- A card with several milestones says which milestone the next run does, in its own `## Done when (this run: …)` section.
- One card is one outcome. Big work becomes an epic with work-package sub-cards, and the epic's table gives their order.

- Mark sensitive or irreversible work `## Risk` with `Strict` on the next line. Storm posts an execution note before pickup.

**Before setting `agent:ready`:** card lint passes · assigned to the builder's account · it is the next card in line and nothing else is waiting.

## Message format
Line 1 of every comment: `<sender> → <receiver> · <TYPE>`, e.g. `🤖 Claude → Storm · FIX`. Write short and plain: tables for status, file:line for evidence, no filler.

| Type | When | Label afterwards |
|---|---|---|
| `REPORT ✅ / ⚠️ / ⛔` | Builder finished / partly finished / can't go on. Table `Done when \| Evidence`, pushed commits, test results, *Decisions I made*, open questions | ✅ ⚠️ → `agent:review` · ⛔ → `agent:blocked` |
| `FIX (round n of 2)` | Review found real violations. Table `Rule \| Evidence (file:line) \| Finding \| Fix`. After two rounds, ask the owner | `agent:ready` |
| `AGREE` | Verified. More milestones → `agent:ready`; last one → close the card | `agent:ready` or closed |
| `❓` question | Someone needs an answer. Only dependent work stops | `agent:blocked` |
| `ANSWER` | The answer. Decisions also go into the epic | `agent:ready` |
| `STEER` | Change of direction or priority | unchanged |

## Blocked and unblocking
- A builder blocks a card when it can't go on, and says exactly what it needs.
- The reviewer or the owner unblocks it with a **decision** (ANSWER), an **action** (login, secret, setting) or an **intervention** (STEER, or a fixed card). Then they set `agent:ready`.
- The reviewer answers technical questions. Product decisions and owner-only actions go to the owner, and the card stays Blocked until they answer.
- A failed attempt stops. Storm retains safe work on the workflow branch and links it in the Blocked REPORT. Apply a new `agent:ready` event to resume; pickup does not retry the same event.
- For an `epic`, use a top-level `## Journey` section with `- [ ]` milestone lines. Indent details under their milestone. Each tick gives the worker only the first unchecked milestone, its indented details and its stage heading, and uses `trunk-based-dev`. After landing, Storm checks that line, adds the commit underneath, and puts the epic back in Ready if there is another milestone. The first failed attempt requeues that milestone; the second blocks it. A question or infrastructure blocker stops without adding a strike.
- If a retained branch belongs to a different milestone, Storm saves it under `card/<number>-<short milestone hash>` and starts the next run from `main`.
- Do not edit an epic while it is Running. GitHub does not offer a conditional issue-body edit; Storm re-reads the issue immediately before changing the checkbox.
- After two strikes, boev can approve a retry by starting a card comment with `🔁 Retry approved by boev`, then applying a fresh `agent:ready` event. Only strikes after the newest such comment by boev count; prior REPORTs stay intact.
- After editing a card to unblock it, check it against the card rule again.

## Building
- Read the card, its thread, the parent epic, and the Agent room.
- **Decide, don't ask:** make reversible choices yourself and list them under *Decisions I made*. Stop only for irreversible actions, secrets or private data.
- Run the checks the card or repo names. Never land a change if they fail. Report ⛔ and the retained branch instead.
- A board run may delete tracked files inside its source scope. Instruction files (`AGENTS.md`, `CLAUDE.md`, `STARTUP.md`), dot-folders and private roots stay protected.
- In REPORT, name the acceptance flow, starting state and observed result for each Done when item. Do not claim a human smoke you did not observe.
- Each commit title says what changed, in one line.
- Never commit credentials, keys, browser profiles or private documents.
- The timebox is advice. Keep going while you're making progress; report ⚠️ only when a run really can't continue, with what's left.

## Reviewing
- Check out the reported commits, run the checks, and compare against every Done when item, the card's notes and the epic's rules. Work that isn't where the report says is a FIX.
- Block only on real violations of the card or the rules, never on taste or extra scope. If something already published breaks the build, say so first and ask for a fix right away.
- If a check fails only because of your environment, compare with the previous commit and say so.

## Writing a card from what someone says
1. Find the one outcome they want. Ask only if the Goal or a Done when item can't be written without guessing.
2. Write Goal, What and Done when. Add Not now, Timebox or Session only when they matter.
3. Leave it in Backlog. It moves to Ready only when the owner puts it in line.
