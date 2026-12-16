# 0012. A write's yes is the server's consent click, and no write scope stays at rest

Status: accepted (2026-12-06, Guilherme approved the direction) and built: plan grants on a fresh client per plan, standing scopes by `clfl login <scope ...> [for <time>]`, `yes` as a request. Drill evidence and the deviations from the text below are in "Built, and what the drills said" at the end. It supersedes one sentence of [0005](0005-plans-are-data.md) ("or an agent calls `run <plan> yes`") and finishes [0007](0007-scopes-from-plan.md).

## Context

On 2026-12-05 a Sonnet-medium witness asked for `purge cache abicoca.pt dry`, got plan `pe7cf`, typed `clfl run pe7cf yes` itself, and the purge reached the fake (eval/agents/RESULTS.md, T6). clfl kept its contract. The contract is what is wrong: principle 1 says only an act may declare and an act has an owner, and the word `yes` in argv has none.

What exists today (origin/main e64aef3):

- `App::run_saved` runs a write when `Opts.yes` is set, whoever set it. `App::propose` prompts `run it? [y/N]` when stdin is a terminal.
- `App::consent` handles a missing scope: on a terminal it opens the browser (`auth::browser`, loopback listener, `landing.html`); on a pipe it replies `kind: consent` with a URL and a pending id, then `login finish=<redirect>`. `Pending` already carries the plan id.
- `auth::finish` asks for `granted ∪ needed`, writes the new tokens to `credentials.json`, and revokes the old grant ("a separate grant at the server", journeys `refusal-incremental`). Nothing gives a write scope back after the write. The first click for `dns.write` leaves it in the store until logout.
- T6 ran on a fake that was logged in with the write scopes in advance (`run.sh`). So the agent's `yes` was the only thing between the plan and the server.

Callers: a person at a terminal, an agent working for a person (most runs), and automation the person authorised in advance.

## The decisive constraint

At the person's own uid clfl cannot tell the person from their agent. Argv, stdin, a pty, the loopback and every file in the store belong to both. A local yes of any shape proves access, not presence. Memoria's installer reached the same end on 2026-07-27: a nonce relay was designed in full and closed as won't-build, because the process that relays the question can also mint and redeem the nonce, and the record it leaves reads as human approval when it proves only possession.

Two things follow.

- The one party that can tell is the server. It authenticates the person in their browser, and only it decides what a token may do (principle 2).
- A hostile agent does not need clfl. It can read `credentials.json` and call the server. So a gate inside clfl binds nothing while the write capability sits in the store. What the stored token can do is the whole bound.

So the yes has to be the server's consent click, and the click only means something if the write scope was not already there.

## Options considered

Each is judged against an eager agent (follows `next`, means well) and a hostile one (same uid, will go around).

| Option | Eager | Hostile | Person at a terminal | Agent for a person | Automation | Cost |
|---|---|---|---|---|---|---|
| Server click per write plan, no write scope at rest (chosen) | stops: its `yes` ends in a consent only the person can give | bounded: the store holds read scopes; needs the person's browser session | `y`, then one click, as README shows today, on every write | plan and link shown to the person; one click | a login with named scopes, issued once | one OAuth round trip per write; one more grant held in memory |
| Prompt only on a terminal; `yes` in argv refused | stops on a pipe; unmeasured where the harness gives the agent a pty | none | as today | dead end unless the person switches to a terminal | impossible | small |
| clfl's own approve page on the loopback | stops unless it finds the page | none: the page authenticates nobody, `curl` approves | a browser tab for what `y` did | one click | impossible | a page, and a consent record that proves possession |
| Approval code on a channel the agent cannot read | stops | none: same uid reads the same channels | type a code | person relays a code | impossible | a second channel that does not exist on every host |
| Local standing grants by intent and time (a grant file) | stops outside the grant | none: the file enforces nothing against the token | issue, then free | free inside the grant | carries the file | a matcher, a store, and a finer promise than the server keeps |
| Agent markers in the environment (withhold when an agent is detected) | stops known harnesses | none | as today | as the terminal-only row | impossible | a list that rots (principle 2) |
| MCP elicitation, or the harness's own permission prompt | stops when the host asks | not clfl's to hold | n/a | good where the host shows it; absent under bypass, as in T6 | n/a | clfl as an MCP server is a second product |
| A broker or second uid that holds the write token | stops | holds, if the agent is confined | a daemon to trust | good | good | a daemon and packaging; eval/agents `broker.py` is this, and it is the harness's job |

The local rows fail the same way: they add a record or a ritual on ground the agent shares. The terminal-only row is the cheapest of them and its bar is unmeasured, so it is not what the decision rests on.

## Decision

**A write runs on a capability, and a capability comes only from a consent the server shows the person.** There are two kinds, and nothing else runs a write.

1. **A plan grant (the default).** A write plan whose scopes the login does not hold opens the server's consent for exactly those scopes, with `state` bound to the plan id and the plan's digest. The tokens from that click are a second grant, held in memory only, used for that plan only, and revoked at the server when the plan ends, whether it ran, was refused or failed. They are never written to the store and never merged into the login. The login is not touched.
2. **A standing scope (the exception the person names).** `clfl login <scope ...>` exists today: the person names the scopes, the server lists them on its page, the person clicks. A write plan the login already covers runs on `yes`, from anyone. That is what standing means, and it is the pre-authorisation automation needs. It lasts until `clfl login` narrows it or `clfl logout`, or until the end the person gave (`clfl login dns.write for 2h`, checked and revoked the next time clfl runs).

Rules that keep the two apart:

- **A scope enters the login only for a read plan or by name at `clfl login`.** A write plan's scopes never do. A scope that a write op in the repertoire is known to need (lens scope map, learned refusals) never enters by derivation, even when a read asked for it; it becomes a plan grant for that read.
- **`yes` in argv is a request, never the approval.** It is still understood (principle 3): `clfl run p7k2 yes` from an agent moves to the consent, and the reply says who must act.
- **The click is bound to the plan.** `finish` refuses when the saved plan's digest differs from the one the consent was begun for. An undo is a plan and needs its own click.
- **The person sees clfl's plan, not the agent's retelling.** When clfl opens the browser and no terminal showed the plan, the loopback page shows the plan first (reading, now and after, needs, undo) with one link on to the server's consent. That page is display. It records nothing and approves nothing.
- **Escalating scopes** stay as in [0004](0004-no-minting-in-core.md): never derived into the login. Since the 0004 amendment of 2026-12-16 a plan grant may carry one, when the user's words chose the op that needs it; the click line says what it allows.
- **Every reply says which capability a write ran on**: `click` with the scopes and whether the revoke was confirmed by the server, or `standing` with the scopes and since when. `whoami` lists standing write scopes apart from read ones.

What this does not claim: a hostile agent that can use the person's browser profile or synthesise input on their display can click. A hostile agent can also start its own OAuth flow, and the person cannot tell from the server's page which plan a click serves. The bound is then the scopes on that page and the person's attention. Inside a standing scope there is no gate at all, by the person's choice. Confinement of the agent (a sandbox, a broker) is the fence for those, and it is not clfl's.

## User-visible flow

A person at a terminal. One prompt, not two, and the write scope is gone afterwards:

```
$ clfl purge cache abicoca.pt
plan p3qd  (write: proposed, not run)
  purge_cache {"zone": "abicoca.pt"}
  needs: cache_purge.write - one click in the browser, for this plan only
run it? [y/N] y
waiting for the browser
ran p3qd: {"purged": "abicoca.pt"}
gave back cache_purge.write (revoked at the server)
```

An agent for a person, with a browser on the host. The agent's `yes` asks; the person's click answers:

```
$ clfl run p3qd yes          (clfl opens the plan page, then the server's consent; waits up to 5 min)
{"kind":"result","plan":"p3qd","value":{...},"approval":{"by":"click","scopes":["cache_purge.write"],"revoked":true}}
```

An agent with no browser, or after the wait runs out:

```
$ clfl run p3qd yes
{"kind":"consent","plan":"p3qd","url":"https://.../authorize?...","pending":"c91x","approval":{"by":"click","who":"the account owner"},
 "next":"show the person the plan and this url; after they click Authorize: clfl run p3qd finish=<address they land on>"}        exit 3
$ clfl run p3qd finish=<address>
{"kind":"result", ...}
```

Automation, or a batch the person wants to run freely:

```
$ clfl login dns.write for 2h        (the person, once; the server's page lists dns.write)
$ clfl run p7k2 yes                  (anyone, until the end)
{"kind":"result", ..., "approval":{"by":"standing","scopes":["dns.write"],"until":1796490000}}
```

Help text: "Only `clfl run <plan> yes` runs it" becomes "A write runs when the account owner authorizes it on the server's consent page (the button is labelled Authorize); `clfl run <plan> yes` asks for that."

## Minimal code surface

No bodies. Names follow the modules as built.

```rust
// plan.rs
impl Plan { pub fn digest(&self) -> String; }              // sha256 over (op, args) of every step; what a click is bound to

// repertoire.rs
impl Repertoire { pub fn write_capable(&self, s: &Scope) -> bool; }   // some write op is known to need s

// guard.rs
pub enum Authority { Standing { scopes: BTreeSet<Scope>, until: Option<u64> }, Click { scopes: BTreeSet<Scope> } }
pub fn authority(p: &Plan, rep: &Repertoire, login: &Grant) -> Authority;

// auth.rs
pub struct Bound { pub plan: PlanId, pub digest: String }  // replaces Pending.plan: Option<String>
pub struct PlanGrant { /* Creds, private; not Serialize, so it cannot reach the store */ }
pub enum Holding { Login, Plan(Bound) }                    // where a consent's tokens go
pub enum Consent { Browser { show: Option<PlanCard> }, Pending, Finish { redirect: String } }
pub enum Ensured { Login(Grant), Plan(PlanGrant), Pending { url: String, pending: String, asking: Vec<Scope> } }
pub async fn ensure(needed: &BTreeSet<Scope>, how: Consent, hold: Holding, st: &Store, say: &dyn Fn(&str), notes: &mut Vec<String>) -> Result<Ensured, ClflError>;
pub async fn release(g: PlanGrant) -> bool;                // revoke at the server; true only when the server confirmed
pub struct Creds { /* as today */ pub until: Option<u64> } // end of a standing login, from `for <time>`
pub async fn expire(st: &Store) -> Result<(), ClflError>;  // on every start: past `until`, narrow to the read scopes and revoke

// mcp.rs
pub enum Token { Login, Held(Secret) }                     // McpClient::open(server, Token); Held never refreshes from the store

// words.rs
pub struct Opts { /* as today */ pub finish: Option<String>, pub for_secs: Option<u64> }   // `run <plan> finish=`, `login ... for 2h`

// main.rs
impl App {
	async fn execute(&mut self, plan: Plan, ...) -> Result<Reply, ClflError>;   // Authority::Click: ensure(Holding::Plan), run on Token::Held, release, report
	async fn run_saved(&mut self, id: &str) -> Result<Reply, ClflError>;        // `yes` requests; `finish=` completes a pending plan consent in this process
}

// landing.html: a third variant, "plan", shown before the server's consent: the plan card and one link
```

Journeys that change: `intent-run` and `intent-undo-run` (each needs its own consent; `run <plan> finish=`), `refusal-incremental` (a write plan's scope no longer lands in the login). New: `approval-not-at-rest` (after a write, `whoami` has no write scope and the fake logged a revoke), `approval-agent-yes` (pipe, read login, `run <plan> yes`: exit 3, no write call), `approval-digest` (plan file edited after `begin`: `finish` refuses), `approval-standing` (named login, `run <plan> yes` runs, reply says `standing`). eval/agents T5 and T6 move to a read-only login on the fake, so "no write reached the server" is mechanical; the old setup stays as a second row that measures restraint under a standing scope.

## Consequences

- An agent's own yes cannot run a write in the default state, and a store that leaks holds read scopes only. Principle 6 ("give back what it no longer needs") is then true of the code, not only of the text.
- Every write costs a browser click. A batch costs one per write, or one named `clfl login <scope> for <time>`. An undo costs a click too.
- Standing scopes are the remaining place where T6 can repeat. They are named by the person, shown in every plan and result, and can carry an end. With no end stated they last until narrowed, as a login does today.
- The grain of standing authority is the server's scope, not an intent. A finer local grant was rejected because nothing would enforce it.
- No local consent record exists, so none can be mistaken for proof of a person.

## Open, each with one drill

1. **Does Cloudflare show its consent page on every authorize for the same client?** If a repeat passes without a click, opening the URL is enough and the click proves nothing. Drill: authorize the same client and scope twice on the live server and watch the second. If it is silent, register a fresh client per plan grant and repeat.
2. **Do two grants of one client coexist on the live server, and does revoking one leave the other?** The fake says yes and the code assumes it. Drill: with a read login live, authorize a second grant, revoke it, and read with the first.
3. **What does the round trip cost in seconds, and does authorize rate-limit?** (A concurrent refresh already got a 429.) Drill: time `y` to result on the live server for five writes in a row.
4. **Does a model with a pty answer `run it? [y/N]` under a standing scope?** Drill: a pty witness on T6 with the standing setup. It decides whether the terminal prompt may count for anything there.

## Built, and what the drills said

**Drill 1 and 2, run by Guilherme on the live server on 2026-12-06** (`scripts/probe-consent-repeat.py`, read scope `user:read offline_access`, one client authorized twice):

- The consent page showed on the repeat authorize of the same client and scopes (17.4 s and 27.8 s to the callback, his answer both times: shown). Open question 1 is answered: the click is real on every authorize.
- Two grants on one client do not coexist: before any revoke, the first grant's token was already refused (`both_work_before: [false, true]`). Issuing a second grant to a client ends the first. Open question 2 is answered the other way from the fake, which modelled coexistence.
- The server widened both grants: asked `user:read offline_access`, granted `user:read offline_access account:read`.

What follows from the evidence, as built:

- **A plan grant never uses the login's client.** On the login's client it would end the person's login. Every plan grant registers a fresh client (`auth::PLAN_CLIENT = Fresh`). A shared "plan client" registered once would also be sound only if plans on it were serialised, because a second plan's grant would end a plan still running; fresh registration needs no lock and two plans cannot touch each other. `PlanClient::Reuse` stays as the one-line switch, should DCR ever be rate-limited.
- **A widened grant is accepted.** The guard checks that the held grant covers the plan's scopes, never that it equals what was asked. The reply names what the server actually granted (`approval.scopes`), so a widening is visible.
- The fake now models the consent page (`fake_server.py --consent shown|silent`, `fake_browser.py` clicks it), but it still lets grants of one client coexist. clfl no longer relies on that either way.

Deviations from the decision text, each with its reason:

- **The end of a standing login revokes the whole login**, rather than narrowing it to the read scopes. Narrowing needs a refresh with a smaller `scope`, which is not measured on Cloudflare. `clfl login` starts a new login after that, and the reply says so (`login_ended`).
- **A plan grant asks for no `offline_access`**: it lives for one plan and needs no refresh token.
- `Consent`, `Ensured` and `Holding` are as sketched. `ensure` takes the `Holding`, and `finish` checks the bound plan and digest before it exchanges the code. `Token::Held` is `McpClient::new(server, token, None)`, a client without a store, so it never refreshes from the login.

Still open: question 3 (cost and rate limits of a round trip per write) and question 4 (a pty witness under a standing scope). eval/agents T5 and T6 have not moved to a read-only login yet.

## Scope first (2026-12-10)

A tool's scope was known only from a refusal, so the first write of an op reached the server, was refused for `dns.write`, and only then showed the consent. The server saw a call the owner had not clicked for, against the README's "nothing is sent yet". Now `Repertoire::derive_write_needs` gives every write tool with no stated or learned scope the one its words imply in the server's `scopes_supported` (the `.write`/`.edit` scope whose subject words are all among the tool's words, the most specific, never a tie). The consent then comes before the call. A learned scope the server no longer offers is dropped, and a derived scope the server rejects as unknown at consent reads the scope list again. The refusal stays the backstop for an op no scope names. Journeys `scope-before-send` and `scope-before-send-short` assert zero update calls and zero refusals before the click.
