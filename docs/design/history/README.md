# Design history

Verbatim copies of the sketches that came before clfl, from 1 Dec 2026. They are snapshots: never edited. Their CLI examples use long flags, which clfl later replaced with words ([0010](../../decisions/0010-words-not-flags.md)).

## arena-cfrs (Rust CLI `cf`, four files)

- `passthrough.md` - shape A: every call through MCP `execute`. Became the transport choice ([0001](../../decisions/0001-mcp-only-transport.md)).
- `mint.md` - shape C: mint short-lived REST tokens for the work. Rejected as the core ([0004](../../decisions/0004-no-minting-in-core.md)).
- `spec-typed.md` - shape D: generated command tree from the spec. Rejected ([0002](../../decisions/0002-runtime-discovery.md)).
- `synthesis.md` - passthrough base with grafts. Source of the guard, refresh lock, JS literal rule and fake server.

## arena-cfmcp (Python `cfmcp`, three files)

- `minimal.md` - one file, generic verb only.
- `agent-typed.md` - typed verbs over a generic layer, no long flags.
- `synthesis.md` - minimal base with the error envelope, refresh lock and words instead of flags.

## What clfl changed

Both arenas designed a client for a known server. clfl keeps their transport, auth and safety parts and drops every Cloudflare-specific verb. The new part is the loop on top: discovery, the cascade, plans as data, and scopes derived from the plan.

## Review passes

- `sharpen-2026-12-01.md` - one sharpen pass over the first draft of design.md, and what it changed.
