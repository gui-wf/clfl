# Principles

Status: active
Created: 2026-12-01

These are the seeds. A successor who loses every other doc should be able to rebuild the design from them. Each principle states the rule, then the why, then what it rules out. When a case comes up that no doc names, derive from here.

Source: Guilherme's seed of 1 Dec 2026, probe facts of the same day, and rules already proven in Memoria (his memory system).

## 1. Inference may inform. Only an act may declare.

A model's guess is evidence. It never changes the world by itself. An act is something with an owner: the user typing an exact name, the user saying yes, or the server answering.

- **Why:** a wrong read costs a second look. A wrong write can delete a zone. The two failures are not the same size, so they cannot share one threshold.
- **Follows:** a read resolved by meaning may run, with the interpretation shown, because reads declare nothing. A write is always a plan that waits for an act. A model never confirms its own plan.
- **Rules out:** auto-running a write because the confidence is high. Confidence is not consent.

## 2. The server is the source of truth about itself.

clfl knows MCP, OAuth, and how to learn. Everything about Cloudflare (tools, schemas, scopes, operations) arrives at runtime from the server.

- **Why:** Cloudflare changed its MCP tools before and will again. A tool built from a snapshot rots the day the snapshot moves. A tool that reads the server each time cannot fall behind it.
- **Follows:** no generated command tree, no hand-typed Cloudflare verbs. Server-specific knowledge that discovery cannot reach lives in data (a lens), not in code. Cloudflare is a default URL.
- **Rules out:** any code path that names a Cloudflare tool or endpoint. If such a path is the only way, it goes in a lens file, and the core stays blind.

## 3. Meet the user in the middle.

Typos, synonyms, analogies, trial and error and mistakes are how people and agents use tools. They are the normal input, not the exception.

- **Why:** the user knows what they want and not the operation id. The tool knows the operation ids and not what they want. Each side moves part of the way. The tool's part is to understand loose input. The user's part is to answer a short question when the tool cannot tell.
- **Follows:** a cascade that tries the cheapest understanding first. A question, with typed choices, when two readings are close. Every correction kept, so the user's words become exact matches next time.
- **Rules out:** "unknown command" as a final answer. Rejecting input is allowed only together with the nearest things clfl does understand.

## 4. Cheapest sufficient evidence first.

Exact match, then form, then meaning, then a decision model, then a generative model. Stop at the first stage whose evidence passes its admission rule.

- **Why:** most input is exact or one typo away. Running a model on it wastes time and power, and adds a way to be wrong. Each stage's threshold is measured, not chosen: form counts only at Jaro-Winkler >= 0.93 (measured on Cloudflare's vocabulary in eval/tolerance; Memoria's 233 strings gave 0.90), meaning must beat its field by a measured noise gap.
- **Follows:** latency stays near zero for practised users. Models run only when they add information.
- **Rules out:** one big model call that does everything. It is slow, unmeasurable per step, and cannot be checked.

## 5. A plan is data.

Every action is a value first: the steps, the arguments, where each argument came from, the scopes it needs. The plan is shown, dry-run, confirmed, run, and logged.

- **Why:** data can be checked against the discovered schemas, diffed, saved, handed to an agent, replayed, and undone. Code that acts directly can do none of that.
- **Follows:** the same plan serves the human (rendered) and the agent (JSON). An undo is a plan too. A refusal is attached to the plan that caused it.
- **Rules out:** model output that is executed. A model fills fields in a plan. The deterministic core validates them.

## 6. Ask for what the task needs, and give back what it no longer needs.

Scopes come from the plan, not from a preset list. The click covers exactly the scopes this request needs. Scopes are revoked when they are no longer wanted.

- **Why:** standing access is risk with no work attached. The OAuth server keeps an old refresh token valid until the newer one is used, so dropping a scope locally does not drop it on the server. Only a revoke does.
- **Follows:** incremental consent, revoke on logout and on narrowing, and refusal of scopes that grant more than themselves (minting API tokens) unless the user names them.
- **Rules out:** a "full access" login for convenience.

## 7. A refusal is information.

A missing scope, an unknown path, an invalid field, "no OAuth scope covers this endpoint". Each one names something the next attempt can use.

- **Why:** trial and error is a way of learning the tool. The error that says what was missing turns a failure into the next step.
- **Follows:** refusals are parsed into structured observations and fed back to the planner. Every error ends with the command that would move forward.
- **Rules out:** errors that only say no.

## 8. No version thinking.

Capabilities come from discovery and intent, not from a release plan. When the server gains a tool, clfl can use it that day. When a local engine gains an op, the cascade uses it when present.

- **Why:** a feature gated by "v2" waits for a person to unlock it. A feature that falls out of discovery is there as soon as it is possible.
- **Follows:** every optional part degrades to absence, never to an error. No engine means exact and form matching only. No lens means tools as they are.
- **Rules out:** feature flags tied to versions, and roadmaps that decide what the tool may do.

## 9. Built to outlive its author.

clfl is a stepping stone. Someone who is not Guilherme will maintain it, or rebuild it.

- **Why:** a tool whose reasons live only in one head dies with that head's attention.
- **Follows:** every decision is recorded with what was rejected. Every probe fact carries a date. The principles come before the design, so the design can be regrown.
- **Rules out:** clever code without a recorded why.
