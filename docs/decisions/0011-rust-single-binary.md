# 0011. One Rust crate, one binary, MIT

Status: accepted (2026-12-01)

## Context

clfl is meant to outlive its author and run on any machine, including under agents. Guilherme works in Rust, Nix and Python. The earlier Rust sketch (arena-cfrs) already chose its crates.

## Options considered

- One Rust crate, `clfl` binary, Nix flake with crane (chosen).
- Python single file (arena-cfmcp) - easy to audit, but the fake server with boa, the lock discipline and the latency target fit Rust better.
- A workspace of crates - boundaries before there is code to bound.

## Decision

One crate. Modules as in design.md section 10. MIT license, Guilherme Fontes. Future public repo `github.com/gui-wf/clfl`.

## Consequences

- Split into crates only when a second binary needs a module.
