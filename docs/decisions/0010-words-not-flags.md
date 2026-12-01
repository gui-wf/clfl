# 0010. Words and key=value, not long flags

Status: accepted (2026-12-01)

## Context

Guilherme's text rule bans double hyphens everywhere, help text included. arena-cfmcp reached the same answer. clfl's main input is free words anyway.

## Options considered

- Reserved leading words plus `key=value` options (chosen).
- clap-style long flags - break the text rule and split the grammar between "intent words" and "machine flags".

## Decision

The grammar is in design.md 1.1. A reserved word at the start is a command; everything else is intent.

## Consequences

- An intent that starts with a reserved word (`show me ...`) needs care: reserved words take fixed arity, and a mismatch falls back to intent.
