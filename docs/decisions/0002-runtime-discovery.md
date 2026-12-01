# 0002. Discover the repertoire at runtime; no generated command tree

Status: accepted (2026-12-01)

## Context

The spec behind `search` has 2354 paths and 3776 operations and no `operationId` [V, 1 Dec 2026]. Cloudflare can add or remove MCP tools at any time. The seed asks for a tool that keeps working when that happens.

## Options considered

- Runtime discovery of tools, schemas and scopes, cached by fingerprint (chosen).
- A command tree generated from the spec at build time (arena-cfrs `spec-typed.md`) - names come from heuristics because there is no operationId, the snapshot goes stale, and the binary grows. Rejected.
- Hand-typed verbs for common resources (arena-cfmcp `agent-typed.md`, the `cf dns` verbs in arena-cfrs) - each one is code that names Cloudflare and invites the next contributor to add another. Rejected.

## Decision

The core reads `tools/list`, OAuth metadata and lens catalogs at runtime. Nothing in the code names a Cloudflare tool or endpoint.

## Consequences

- A new server tool is usable the day it appears.
- First-run latency depends on discovery. A disk cache and background refresh keep the first line under 100 ms afterwards.
- Common tasks get no hand-tuned shortcuts. History and the cascade have to make them feel direct instead.
