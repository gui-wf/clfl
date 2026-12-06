# Refusal to one-click scope add

When a write needs a scope the login does not hold, clfl does not dead-end: it asks the server for exactly that scope, for that plan only (decision 0012). The grant is held in memory, runs that plan, and is revoked when the plan ends. The login keeps its read scopes. A read that needs a new read scope still adds it to the login.

## Sub-features

- `refusal-read` reads the server's `missingScope` field from a refusal (a write whose scope clfl did not know yet is tried on the login first; the refusal names the scope and nothing is written).
- `refusal-consent-pipe` agent path, no browser: `kind: consent` with `missingScope`, `asking` (exactly the plan's scopes), `plan`, `approval.by: click`, `next: clfl run <plan> finish=<address>`, exit 3.
- `approval-agent-yes` (T6): the agent's own `run <plan> yes` runs nothing.
- `approval-not-into-login`: a plan's consent cannot be finished into the login (`login finish=` refuses, `plan_consent`).
- `intent-run` / `approval-not-at-rest`: `run <plan> finish=<address>` runs on the plan grant, `approval.revoked: true`, and `whoami` has no write scope after.
- `intent-undo-run`: an undo is a plan with its own click. On a pipe with a browser, clfl opens its plan page first (`plan=shown` in browser.log), then the server's consent.
- `refusal-one-click` person path: one `run it? [y/N]`, then the browser, then `gave back <scope> (revoked at the server)`.
- `approval-digest`: a plan edited after its consent began is refused at `finish` (`plan_changed`, exit 4), before any token exchange.
- `refusal-incremental` / `approval-standing`: `clfl login dns.write` (named by the person) is a standing scope; the old login is revoked after the new exchange; a write it covers runs on `yes`, `approval.by: standing`. `approval-standing-ends`: `login ... for 2s` is revoked on the first run after its end.

## Driving it with drive.py

Preconditions: logged in with `zone.read dns.read` only. `--no-browser` drops `BROWSER`, so clfl acts as on a host where it cannot open one.

- **Plan.** `drive.py $ID 20-plan --pipe -- update dns record zone=skyisnt.blue name=lifeq-demo.skyisnt.blue type=CNAME content=lifeq.pages.dev`. Exit 11.
- **Agent yes.** `drive.py $ID 21-run --pipe --no-browser -- run <plan> yes`. Exit 3, `asking` = `dns.write`. Every `tools/call` in `.server.jsonl` is a `refusal`.
- **Click.** `RED=$($S/helpers/fake_browser.py print "<url>")` (the fake shows its consent page; the stand-in clicks it), then `drive.py $ID 22-finish --pipe -- run <plan> finish="$RED"`. Exit 0, `approval.by: click`, `revoked: true`.
- **One click (person).** `drive.py $ID 24-purge --expect 'run it\?' --send 'y\n' -- purge cache abicoca.pt`.

## Gotchas

- `fake_server.py --consent shown` (default) shows the page on every authorize, as Cloudflare does (measured 2026-12-06); `--consent silent` skips it on a repeat of the same client and scopes. The fake still lets two grants of one client coexist; Cloudflare does not (a second grant ends the first), which is why every plan grant registers its own client.
- An escalating scope (`account-api-tokens.write`) must never be the `asking` of a derived consent. The fake does not yet have a tool that refuses with it.
