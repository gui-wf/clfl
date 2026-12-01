# cfmcp synthesis (contract for the implementer)

## Scores (1-5)

| criterion | minimal | agent-typed |
|---|---|---|
| auditability | 5 (one file, ~450 lines, one transport path) | 3 (12 modules, resolver, cache, config) |
| interface depth | 5 (api + js/search/docs reach the whole API) | 3 (wide surface: zones, dns x4, d1, pages, plus the generic layer) |
| headless/agent usability | 4 (racing loopback and paste, stable exit codes) | 5 (envelope with code and hint, dns upsert, dry run) |
| token handling security | 4 | 5 (flock plus re-read on refresh, no token args, least-privilege default) |
| testability | 4 | 4 (more to test; pure planner is good) |
| safe extension by copying the nearest example | 4 (nothing to copy except one verb; low drift) | 3 (each resource module invites ad-hoc path, selector and scope code) |

## Synthesis decision

Base: **minimal**. A single file with one transport path (`api` builds the `execute` JS via json.dumps) is the auditable core. Search over the spec plus `api` already covers every Cloudflare endpoint without typed code that drifts.

Grafts, all from agent-typed:
1. **Error envelope with a stable code and a hint.** `CfmcpError(code: str, message, exit, details, hint)`. Codes: AUTH (exit 3), USAGE (exit 2), API (exit 1), PROTOCOL/NETWORK (exit 4). The error goes to stderr as `{"ok":false,"error":{"code","message","details","hint"}}`, and `hint` is the next command to run, for example `cfmcp login scopes=dns.write`. On success, stdout stays the raw tool JSON, as in minimal.
2. **Refresh under a lock.** `access_token()` takes `fcntl.flock` on `credentials.lock`, re-reads the file, refreshes only if the token is still near expiry, and saves the rotated refresh token atomically before using it. On invalid_grant it deletes the token fields and exits 3. A test runs two processes and expects exactly one refresh.
3. **No long flags, and least-privilege scopes.** The text rule bans `--`, so options are words and `key=value`: `login headless`, `login scopes=a,b`, `api GET /zones query.name=x body=@-`, `pretty`. The default scopes are `offline_access user:read account:read zone.read dns.read`. Writes are opt-in, and the AUTH hint names the missing scope. Tokens are never accepted as argv or env.

Rejected from agent-typed: typed resource commands (zones, dns add/upsert/rm, d1, pages), the name-to-id resolver, tty tables, the config file, the multi-module package and a persisted DCR client. Each one adds code to audit and gives contributors a template to copy. Instead, the README gets a recipes section (for example, a DNS upsert written as `cfmcp js`). Rejected from minimal: `--` flags.

Unchanged from minimal: the module sections, `CFMCP_BASE` and `CFMCP_CREDENTIALS` (credentials 0600 in a 0700 dir, atomic write, the reader refuses group or other readable files), a fresh DCR on each login with the port bound before registering, PKCE S256 with state and the resource parameter, the race between the loopback listener and a stdin paste (full URL or bare code, state checked with compare_digest), a 401 causing one refresh and one retry, SSE or JSON parsing, the optional `probe`, the fake server (which 403s the default UA), the test plan plus the graft tests, a grep test for `--`, em dashes and emojis in the help and README, and the flake layout (writeScriptBin or format=other, checks running unittest). MIT license, author Guilherme Fontes.
