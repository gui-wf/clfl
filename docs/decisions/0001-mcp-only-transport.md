# 0001. MCP is the only transport

Status: accepted (2026-12-01)

## Context

The one-click OAuth token from `mcp.cloudflare.com` is rejected by `api.cloudflare.com` with a 400 [V, 1 Dec 2026]. It works only through the MCP server's tools. Today those are `docs`, `search` (JS over the OpenAPI spec) and `execute` (JS with `cloudflare.request`; hosts outside the API base are blocked) [V].

## Options considered

- MCP only (chosen) - the one credential the click gives reaches the whole API this way, and the server enforces the grant.
- Mint a REST token and use REST for the work (arena-cfrs `mint.md`) - two transports, a broad grant, and a bearer on disk or in flight per task. See 0004.
- Dual transport with a stored REST token (arena-cfrs `spec-typed.md`) - same objections.

## Decision

Every action is a `tools/call` on the MCP server. clfl has no REST client.

## Consequences

- What the click allowed is what a call can do, enforced by the server.
- Sandbox limits on `execute` (size, CPU, subrequests) bound what one step can do [U]. Large jobs become several steps.
- Interop with terraform or wrangler is out of the core.
