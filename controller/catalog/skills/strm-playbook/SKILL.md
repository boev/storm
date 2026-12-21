---
name: strm-playbook
description: Use when someone asks how Storm is used, how to run a card, or where card decisions and failures go.
license: Apache-2.0
metadata:
  category: storm
  tags: workflow, board, strm
  version: "1.0.0"
compatibility: Rust strm 2.0.0
---

# Storm use playbook

Commands below target Rust `strm` 2.0.0 (`strm/Cargo.toml`). Recheck them when the CLI version changes. This is a route map, not a second rulebook: the current Ready checks, board roles, review/landing rules, and failure policy live in the configured Agent room. Read that thread and the card before acting.

## Start a manual session

`strm ai` opens the session menu; choose **New session** or a recent session. To start new without the menu:

```sh
# Rust strm 2.0.0
strm ai --new
```

Example: start a new chat, then ask it to explain the card or help with the requested task. For setup questions, load [strm-setup](../strm-setup/SKILL.md).

## Write a card and get it Ready

Draft one observable outcome on the board. Example:

```markdown
## Goal
See when a card has moved to Review.

## What
Show the card's current lane in the board view.

## Done when
- [ ] With card 42 in Review, the board view shows Review.

## Skills
board
trunk-based-dev

## Risk
Ordinary
Display-only change.
```

Use [board-craft](../board-craft/SKILL.md) for drafting. With a configured board, check the issue's shape and named skills with:

```sh
# Rust strm 2.0.0
strm board lint 42
```

A passing lint is not Ready. Follow the current checks in the project’s board policy; only then should the owner put the card in Ready.

## Run a card by hand or from the board

For a manual, card-specific session on a configured board:

```sh
# Rust strm 2.0.0
strm ai 42
```

This starts the card session and moves the card to Running. Example: replace `42` with the issue number. For the board worker to process its next eligible Ready card:

```sh
# Rust strm 2.0.0
strm board tick
```

`tick` can claim and run work; use it only when board pickup is intended and configured. The board rules govern eligibility and reporting.

## Delegation and risk

Every card starts on the orchestrator (Sol by default). It decides whether to delegate and which models to use. Put `agents: none` on its own line under `## Model` only when the card should run inline without subagents. See the `board` skill for model pins. Do not add `## Complexity`; lint notes that it ignores this section on older cards.

Use `## Risk` for potential harm, not coordination. Even small work can be `Strict`. Use the project’s board policy for the current gate rules.

## Pick skills; keep the template

The board adds `board` and `autonomous-execution` automatically. In `## Skills`, choose one workflow skill and add project skills by exact name when they apply. Example:

```markdown
## Skills
board
trunk-based-dev
strm-playbook
```

Use the [trunk-based-dev skill](../trunk-based-dev/SKILL.md) for the landing workflow; the project’s board policy defines current skill eligibility.

## Review and land

Follow the selected workflow skill and the project’s board policy. Example: on `FIX`, address each finding and rerun the affected checks; after review agrees, land through `trunk-based-dev`. Do not skip required gates or publish a board-run candidate yourself.

## When a run fails

If a failed code/check run produced a candidate, the worker retains it on `card/<number>`. Example: report the failed check and retained branch; follow the project’s board policy for retry and strike handling. Do not discard the candidate or start duplicate work to bypass a strike.

## Decisions and problems

Use the project’s decision log. Link evidence and the affected card rather than copying a decision into this playbook.

## Change settings

In a session, ask the AI to help change a setting; use [strm-setup](../strm-setup/SKILL.md) to review the plan and approve any apply. Example: “Help me change my default model.” To use the local dashboard instead:

```sh
# Rust strm 2.0.0
strm dash
```

Open its local URL, change the setting, and save. These are Storm settings, not project configuration.
