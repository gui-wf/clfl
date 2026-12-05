# Decisions

One record per decision. Write-once: superseded, never edited. [V] marks a fact from a live probe on the date given.

- [0001](0001-mcp-only-transport.md) - MCP is the only transport
- [0002](0002-runtime-discovery.md) - discover at runtime; no generated command tree
- [0003](0003-lenses-are-data.md) - server-specific knowledge lives in lens files
- [0004](0004-no-minting-in-core.md) - no API-token minting in the core
- [0005](0005-plans-are-data.md) - every action is a plan; writes wait for an act
- [0006](0006-cascade-and-admission.md) - cheapest-first cascade with measured admission
- [0007](0007-scopes-from-plan.md) - scopes come from the plan; narrowing and logout revoke
- [0008](0008-shared-engine.md) - models run on the shared local engine
- [0009](0009-constant-programs-and-path-guard.md) - constant programs, JSON-literal arguments, path guard
- [0010](0010-words-not-flags.md) - intent words first, flags accepted too
- [0011](0011-rust-single-binary.md) - one Rust crate, one binary, MIT
- [0012](0012-write-approval-authority.md) - proposed: a write's yes is the server's consent click; no write scope at rest
