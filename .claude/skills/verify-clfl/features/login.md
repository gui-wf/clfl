# Login

A user gives clfl access to their account by approving one consent page, in a browser or, for an agent with no browser, by pasting the address they land on. clfl never shows a token and can say who it is logged in as.

## Sub-features

- `login-browser` opens `$BROWSER` on the consent URL and catches the redirect on a 127.0.0.1 listener.
- `login-headless` replies `{"kind":"consent","url":...,"pending":...}` with exit 3, then `login finish=<url>` completes it.
- `login-whoami` shows server, scopes and expiry, no token.
- `login-deny` keeps the old login when consent is refused.
- `login-refresh` renews an expired access token once, quietly.
- `login-logout` revokes both tokens at the server and deletes local credentials.

## How to get to it (user POV)

- `clfl login [scope ...]` in a terminal.
- `clfl login headless` (agent or ssh), then `clfl login finish=<address>`.
- Implicitly, when a plan needs a scope (see refusal-scope-add.md).
- `clfl whoami`, `clfl logout yes` (a bare logout off a terminal is refused).

## Driving it with drive.py

Preconditions: launched run, not yet logged in (doctor shows `WARN login`).

- **Browser.** Run `drive.py $ID 01-login -- login zone.read dns.read`. Transcript ends `logged in; scopes: dns.read offline_access zone.read`, exit 0. `01-login.server.jsonl` has `register`, `consent` approved, `token` ok.
- **Whoami.** Run `drive.py $ID 02-whoami --pipe -- whoami json`. JSON with `scopes` and `expires_in`; the canary at cleanup reports 0 files with a token.
- **Headless.** Run `drive.py $ID 03-headless --pipe -- login headless`. Exit 3, JSON `kind: consent`. Approve as the user: `RED=$($S/helpers/fake_browser.py print "<url from 03>")`. Then `drive.py $ID 04-finish --pipe -- login finish="$RED"`: exit 0, `kind: login`.
- **Refresh.** Launch with `FAKE_TTL=5`, log in, wait 6 s, run `drive.py $ID 05-after-expiry --pipe -- list zones`. Exit 0; `.server.jsonl` has one `"grant": "refresh_token"` line.
- **Logout.** Run `drive.py $ID 06-logout-bare --pipe -- logout`: exit 11, `needs_yes`, nothing revoked, credentials still on disk. Then `drive.py $ID 06-logout --pipe -- logout yes`. `.server.jsonl` has two `revoke` lines with `found: true`. Then `whoami json` exits 3.
- **Live (read-only).** `doctor.py live` with `CLFL_LIVE_STATE` set; see SKILL.md Doctor.

## Gotchas

- `$BROWSER` must be `fake_browser.py`. If clfl ignores `$BROWSER` and calls xdg-open, that is a bug: stop the run, it would reach his desktop.
- The headless redirect points at a port nobody listens on. That is the design: the user copies the address bar.
- The fake matches redirect URIs exactly, port included. Cloudflare's rule is open question 2 in docs/open.md.
- Login deny is not yet a recipe: `fake_browser.py deny` exists, the stand-in was not driven through it.
