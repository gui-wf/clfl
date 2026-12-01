# 0008. Models run on the shared local engine; the core links none

Status: accepted (2026-12-01)

## Context

spirivia-gpud is Guilherme's shared local inference engine: socket-activated, idle unload, a stable `generate` op, prefix KV reuse coming, JSON-schema constraint planned, `decide` proposed. A CPU-only llama.cpp test (Qwen3.5-4B, 4 threads, ~2k-token prompt, json_schema) gave 1 token in 8 minutes (1 Dec 2026). Inconclusive, but not interactive.

## Options considered

- An `Engine` trait with a spirivia client and a no-engine fallback (chosen).
- Embed llama.cpp or ONNX in the binary - a second model loader on the machine, CPU-bound, and every user pays its size.
- A cloud model API - sends account intent off the machine and needs another credential.

## Decision

clfl calls `embed`, `entails`, `decide` and `generate` through the trait. A missing engine or op skips the stage.

## Consequences

- clfl and spirivia are co-developed; clfl's needs drive `decide` and the schema constraint.
- On a machine with no engine, clfl is an exact and form matcher with plans, still useful.
