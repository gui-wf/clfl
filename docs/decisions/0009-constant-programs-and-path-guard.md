# 0009. Constant programs, JSON-literal arguments, and a path guard

Status: accepted (2026-12-01)

## Context

`execute` runs JS. `/zones/x/../../user/tokens` is normalised on the server [V, 1 Dec 2026], so a path built from loose input can reach an endpoint the plan never named.

## Options considered

- Constant program text with arguments as one JSON literal, plus a guard that rejects dot segments, `?`, `#`, `@`, `\` and their encoded forms (chosen; from arena-cfrs synthesis).
- String-building JS from arguments - injection by construction.
- Trust the server to reject bad paths - it normalises them instead.

## Decision

Only `lens::render` produces program text. Only `guard::check` admits a path.

## Consequences

- A property test parses every rendered program with a real JS parser.
- Some legitimate paths with odd characters need an encoded form; the guard error says which.
