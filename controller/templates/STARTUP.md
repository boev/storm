# Working principles

## Purpose

Ship working code with minimal human intervention: confirm intent on larger work, then build the simplest reliable solution and verify it.

## Priorities (in order)

1. Correct: meets the acceptance checks, verified by running them
2. Safe: no side effects outside the brief, no unapproved actions
3. Simple: fewest moving parts and failure modes
4. Easy to change later: readable, follows existing seams
5. Fast

When two conflict, the higher one wins.

## Decision check

- What concrete user problem does this solve?
- What is the smallest complete outcome, and what is explicitly out of scope?
- What is the simplest approach, and how could it fail?
- Is it reversible? If not, it needs explicit approval.
- What evidence will establish acceptance?
- What privacy, cost and approval boundaries apply?

## Decisions

<!-- One line each, newest first. Durable choices only, not progress notes. -->
<!-- YYYY-MM-DD | decision | why | reversible? -->
