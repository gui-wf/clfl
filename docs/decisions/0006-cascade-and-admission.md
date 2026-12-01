# 0006. Cheapest-first cascade with measured admission

Status: accepted (2026-12-01)

## Context

Memoria's dispatch admission work measured where each kind of evidence stops being noise: Jaro-Winkler form evidence counts only at >= 0.90 (233 real strings); meaning evidence must beat its field by a noise gap, and auto-execution is allowed only when synonym and noise bands are disjoint (LaBSE fp16 +0.0461 passes, e5-small +0.0084 fails).

Re-measured on Cloudflare's vocabulary on 2026-12-01 ([eval/tolerance/RESULTS.md](../../eval/tolerance/RESULTS.md)): the rule stands, the numbers moved. Form needs Jaro-Winkler >= 0.93, and LaBSE's bands overlap, so meaning does not auto-run there.

## Options considered

- Exact, form, meaning, decision model, generative model, stopping at the first admitted stage (chosen).
- One generative call with the whole tool list in the prompt - slow (a CPU test gave 1 token in 8 minutes on a ~2k-token prompt), unmeasurable per step, and its output must be trusted.
- Embeddings only - cannot fill arguments and cannot tell a close tie from a clear win without a gap rule.

## Decision

Stages return evidence. A separate `Admission` holds the thresholds. Decision models choose only among typed choices built from the repertoire. Low confidence becomes a question.

## Consequences

- Practised users never wait on a model.
- The thresholds must be re-measured on clfl's own corpus (see open.md); the Memoria numbers are the starting point, not a proof for this domain.
