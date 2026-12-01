# 0007. Scopes come from the plan; narrowing and logout revoke

Status: accepted (2026-12-01)

## Context

The server lists ~400 scopes, supports revocation, and keeps the previous refresh token valid until the newer one is used (workers-oauth-provider source) [V, 1 Dec 2026]. Refusals carry a structured `missingScope` [V].

## Options considered

- Derive needed scopes from each plan, ask for `granted ∪ needed` once, revoke the old refresh token after the swap and all tokens at logout (chosen).
- A fixed default scope set at login (arena-cfrs and arena-cfmcp synthesis) - standing access with no task attached.
- Ask on every refusal only - works, but each write would fail once before asking.

## Decision

The Guard computes needed scopes from the lens scope map, the refusal overrides it, and consent is folded into running the plan.

## Consequences

- Most sessions hold only read scopes.
- A wrong scope map costs one extra round trip, not a wrong grant, because the server refusal is the authority.
