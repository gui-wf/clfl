# 0005. Every action is a plan, and writes wait for an act

Status: accepted (2026-12-01)

## Context

Governing rule from Memoria: inference may inform; only an act may declare. clfl uses models to read loose input, so some interpretations will be wrong.

## Options considered

- Plans as data: proposed, checked, confirmed, run, logged; reads may run on admitted evidence, writes need an act (chosen).
- Run whatever the resolver picks, with a confidence threshold - confidence is not consent, and a threshold tuned for reads is wrong for writes.
- Confirm everything, reads included - safe and tiring. Reads declare nothing, so the echo is enough.

## Decision

The `Plan` type is the only thing the runner accepts, and only after `guard::check` wraps it in `Checked`. A write runs only after the user says yes or an agent calls `run <plan> yes`.

## Consequences

- Plans can be saved, diffed, handed to an agent, re-validated against a new repertoire, and undone when prior state was read.
- Each argument carries its provenance, so the user sees which parts a model filled.
