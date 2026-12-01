# 0003. Server-specific knowledge lives in lens files, not code

Status: accepted (2026-12-01)

## Context

Cloudflare's server hides 3776 operations behind three code-mode tools [V]. A client that sees only `tools/list` sees three tools. Mapping "add a CNAME" to an operation needs the spec, a way to call one op, a scope map, and refusal parsing. That knowledge is about Cloudflare, and principle 2 says the core stays blind to Cloudflare.

## Options considered

- A lens: a data file per server with constant program templates, a scope-map rule, escalating scopes and refusal patterns (chosen).
- Cloudflare-specific Rust modules behind a trait - every change at Cloudflare becomes a code change and a release.
- Ask a generative model to write the `execute` JS each time - model output would become code. Violates principle 5 and the injection model.

## Decision

The core reads an optional lens matched to the server URL. Programs in a lens are constant text; arguments enter as one JSON literal. With no lens, operations are the tools.

## Consequences

- Swapping servers is swapping a URL and maybe a lens file.
- A lens is still trusted input: it ships with clfl and is reviewed like code.
- If Cloudflare changes its code-mode tools, only the lens changes.
