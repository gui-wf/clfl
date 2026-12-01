# 0010. Intent words first, flags accepted too

Date: 1 Dec 2026.

## Context

An earlier draft dropped long flags, reading Guilherme's no-double-hyphen rule as covering CLI syntax. That rule governs prose (docs, comments, messages), not command lines, so it decides nothing here. The question is only what a person or agent naturally types.

## Decision

`clfl <intent words>` is the main form. Options are understood in every common spelling: `--dry-run`, `dry-run`, `dryrun`, `dry run` and `key=value` all resolve through the same input cascade as the rest of the line (exact, then form evidence). Help text shows the word form first and the flag form beside it.

## Why

clfl meets its user where they are. People and agents trained on other CLIs type flags; people describing intent type words. Refusing either is a mistake clfl would be making, not the user.

## Rejected

- Words only: rejects the most common CLI habit, on a misread premise.
- Flags only: splits the grammar into intent and machine syntax and makes the free-text form second class.
