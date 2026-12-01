# Refusal to one-click scope add

When the server refuses a call for a missing scope, clfl does not dead-end: it asks for exactly that scope on top of what is granted, and once approved it runs the same plan again.

## Sub-features

- `refusal-read` reads the server's `missingScope` field from the refusal.
- `refusal-consent-pipe` agent path: `kind: consent` with `missingScope`, `granted`, `asking` (= granted plus the missing scope), `plan`, exit 3.
- `refusal-one-click` person path: `open the browser to grant <scope>? [Y/n]`, Enter, then the plan runs.
- `refusal-incremental` the old login stays until the new token exchange succeeds; the old refresh token is revoked after.

## How to get to it (user POV)

- Run any write plan whose scope is not granted: `clfl run <plan> yes`, or answer `y` at `run it?`.

## Driving it with drive.py

Preconditions: logged in with `zone.read dns.read` only.

- **Plan.** `drive.py $ID 20-plan --pipe -- update dns record zone=skyisnt.blue name=lifeq-demo.skyisnt.blue type=CNAME content=lifeq.pages.dev`. Exit 11.
- **Refused (agent).** `drive.py $ID 21-run --pipe -- run <plan> yes`. Exit 3, `missingScope: dns.write`, `asking` = `dns.read dns.write offline_access zone.read`. `.server.jsonl` has `refusal` for `update_dns_record`.
- **Approve.** `RED=$($S/helpers/fake_browser.py print "<url>")`, then `drive.py $ID 22-finish --pipe -- login finish="$RED"`. Scopes now include `dns.write`.
- **Retry.** `drive.py $ID 23-run --pipe -- run <plan> yes`. Exit 0, `kind: result`. `server-store.json` shows the new CNAME.
- **One click (person).** `drive.py $ID 24-purge --expect 'run it\?' --send 'y\n' --expect 'grant' --send '\n' -- purge cache abicoca.pt`. Transcript: `needs: cache_purge.write`, `granted cache_purge.write.`, `ran ...: {"purged": "abicoca.pt"}`. `server-store.json` has `purges: ["abicoca.pt"]`.

## Gotchas

- The fake sends the scope both in `structuredContent.missingScope` and in the text. Cloudflare's exact refusal shape is open question 3; the live pin test owns it.
- An escalating scope (`account-api-tokens.write`) must never be the `asking` of a derived consent. The fake does not yet have a tool that refuses with it.
