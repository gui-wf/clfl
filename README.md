# clfl

Say what you want done on your Cloudflare account. clfl works out which call that is, shows you, and does it once you agree.

```
$ clfl point lifeq-demo at lifeq.pages.dev
I read this as: set DNS record lifeq-demo.skyisnt.blue to CNAME lifeq.pages.dev
  now:   CNAME lifeq-demo -> canned.skyisnt.blue (proxied)
  after: CNAME lifeq-demo -> lifeq.pages.dev (proxied)
  needs: dns.write - one click in the browser, for this plan only
  undo:  clfl run p7k2 undo
run it? [y/N]
```

**Status: the deterministic core is built** (Rust, `nix build`, `nix run . -- list my zones`). Discovery, OAuth, plans, the guard, refusal to one-click scope add, and exact and form matching work against the verify-clfl fake server. The Cloudflare lens has not been run against the live server yet, and the meaning and decision stages only propose (the shared engine has no `decide` op yet). What differs from the design is in [docs/design/deviations.md](docs/design/deviations.md).

## Why

I wanted to change a DNS record from a terminal, and from an agent, without making an API token by hand. Cloudflare now runs an MCP server with one-click OAuth. That covers the credential. It does not cover the other half: knowing which of 3776 operations you mean.

People do not type operation ids. They type "point x at y", misspell the zone, call a record an "entry", try something and see what breaks. Agents do the same, only faster. I believe a tool should take that as its normal input, not as an error to reject.

## What it feels like

- **You say it in your words.** Typos, synonyms, "like the other one but for staging". clfl answers with what it understood, in its words, before it touches anything.
- **Reads just happen.** A read declares nothing, so clfl runs it and tells you how it read your request. If that was wrong, say so, and clfl remembers.
- **Writes wait for you.** Every write is a plan: shown, checked against the server's own schema, then run only when you click Authorize on Cloudflare's own consent page, for that plan only. An agent typing `yes` asks for that click; it cannot give it. Where clfl can read the old state first, the plan carries its undo.
- **You click once, for what this task needs.** clfl asks for the scopes your request needs and nothing more. A write's scope is revoked the moment the write ends, so your stored login holds read scopes only. For a batch or automation, name a write scope yourself: `clfl login dns.write for 2h`.
- **A refusal is a clue, not a dead end.** A missing scope, an unknown field, a path that does not exist: each one goes back into the next attempt.
- **It asks instead of guessing.** When two readings are close, you get a short numbered choice. You answer with a number.
- **An agent gets the same thing as JSON.** Same plans, same questions, same refusals, with stable codes.

## What it is not tied to

clfl reads the server's tool list, schemas and scopes when it runs. When Cloudflare adds or removes a tool, clfl follows. Cloudflare is the default server URL, nothing more. Point it at another MCP server with OAuth and the same loop applies.

Small local models do the guessing: a form match, a meaning match, a decision model that picks from a short list. A generative model fills arguments only when the cheaper steps cannot. They run on a shared local engine (spirivia), not in the cloud. Without a local engine, clfl still works with exact and near-exact input.

## Read more

- [docs/principles.md](docs/principles.md) - the few ideas the whole design grows from
- [docs/design.md](docs/design.md) - architecture, module map, eval harness
- [docs/decisions/](docs/decisions/) - what was chosen, what was rejected, and why
- [docs/open.md](docs/open.md) - what is still unknown, and the next step on each

(MIT license. Guilherme Fontes.)
