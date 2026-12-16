# 0004. No API-token minting in the core

Status: accepted (2026-12-01), amended 2026-12-16 (see the end)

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

## Amendment (2026-12-16): the user's words can name the scope

Status: accepted (2026-12-16, Guilherme: "clfl should take the lead ... getting me that token with those permissions").

The intent of this decision is that clfl never mints on its **own** initiative. When the user's words chose an operation that itself needs an escalating scope ("create a Cloudflare API token with Pages Edit"), the user named it, so asking for it is not clfl's initiative. Before this amendment clfl refused such a plan and told the user to `clfl login account-api-tokens.write`, which would have left the scope in the standing login: more access for longer than the click this amendment asks for.

What changed:

- **A plan's own click may carry an escalating scope** ([0012](0012-write-approval-authority.md) plan grant): bound to the plan's digest, held in memory, revoked when the plan ends. The plan and the click line say plainly what it allows: "account-api-tokens.write lets this plan create API tokens (up to every permission you hold) ... gives it back when the plan ends". The person's Authorize click on the server's page is the approval. `guard::refused_scope(Into::PlanClick, ..)` refuses nothing.
- **The standing login still never takes one by derivation** (`guard::refused_scope(Into::Login, ..)`, used by `consent`). Only `clfl login <scope>` named by the person puts it there.
- **"No OAuth scope covers this endpoint" still stops.** clfl does not mint a token to reach an endpoint OAuth cannot; a token is created only when the user asked for one.
- The body of the token comes from the words, as lens data (`shapes` in the lens, [0003](0003-lenses-are-data.md)): the template, a default name (the sentence said), and the permission groups picked by the words the reading left over. The groups list itself needs `account-api-tokens.write` [V, 2026-12-16] (`GET /user/tokens/permission_groups` answers "No OAuth scope covers"), so the pick runs on the same click, after it; the plan says so, and the result names the group picked. Words that name several groups or none end in a question, and the click is given back.

Rejected: keeping the refusal and suggesting `clfl login <scope>` (the old behaviour: a standing escalation to serve one write); minting inside `execute` to reach the groups list before the click (minting on clfl's own initiative, the thing this decision forbids).
