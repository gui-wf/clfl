# 0004. No API-token minting in the core

Status: accepted (2026-12-01)

## Context

With `account-api-tokens.write`, `execute` can mint, use and delete an ordinary API token inside the sandbox, with permissions beyond the OAuth grant [V, 1 Dec 2026]. Some endpoints answer "No OAuth scope covers this endpoint" [V], and minting is the only way to reach them. arena-cfrs `mint.md` built the core on minting. Its synthesis kept minting as an opt-in interop path.

## Options considered

- No minting in the core; the scope is marked escalating, never derived, and named plainly when the user asks for it (chosen).
- Mint as the core transport - the grant must be maximal and least privilege becomes client-side only. Rejected.
- Mint behind an opt-in word for interop (`token exec`) - useful for terraform, but it is a second product. Left open in open.md.

## Decision

clfl never mints on its own initiative. A plan that hits "No OAuth scope covers this endpoint" says so and stops.

## Consequences

- Some endpoints are out of reach until Cloudflare covers them with an OAuth scope.
- The worst case of a wrong write is bounded by the scopes the user clicked.
