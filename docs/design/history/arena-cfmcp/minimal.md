# cfmcp - minimal sketch (BET: smallest surface)

One file, `cfmcp.py`, about 450 lines, Python 3 stdlib only. One generic verb reaches any API path; three raw verbs expose the MCP tools as they are. JSON in, JSON out.

## 1. Usage first

```
$ cfmcp login                       # opens browser, waits on 127.0.0.1:<random>/cb
logged in: account=abc123 scopes=dns.write zone.write ... expires_in=3600
$ cfmcp login --no-browser          # headless: prints URL, then reads pasted redirect URL from stdin
open this URL, then paste the full address you land on (it may show "cannot connect"):
https://mcp.cloudflare.com/authorize?...
> http://127.0.0.1:53121/cb?code=...&state=...
logged in: ...
$ cfmcp login --scopes "offline_access account:read zone.read dns.write"

$ cfmcp api GET /zones -q name=gui.wf
{"success":true,"result":[{"id":"...","name":"gui.wf",...}]}
$ cfmcp api POST /zones/$Z/dns_records -d '{"type":"A","name":"x","content":"1.2.3.4"}'
$ echo '{"type":"TXT","name":"t","content":"hi"}' | cfmcp api POST /zones/$Z/dns_records -d @-
$ cfmcp api DELETE /zones/$Z/dns_records/$ID

$ cfmcp js 'async () => (await cloudflare.request({method:"GET",path:"/zones"})).result.length'
$ cfmcp js @script.js
$ cfmcp search 'async () => Object.keys(spec.paths).filter(p => p.includes("dns"))'
$ cfmcp docs "how do I proxy a DNS record"

$ cfmcp status        # {"logged_in":true,"expires_at":...,"scopes":[...],"client_id":"..."} never tokens
$ cfmcp logout        # deletes credential file (best effort revoke not available; local delete only)
$ cfmcp probe         # optional: tries the token against api.cloudflare.com/client/v4/user, prints {"direct_api":false,"status":401}
```

Exit codes: 0 ok, 1 Cloudflare/API error (body still printed to stdout as JSON), 2 usage, 3 auth needed (run `cfmcp login`), 4 transport/protocol.
stdout is always exactly one JSON document (or the tool's text when it is not JSON). Diagnostics go to stderr.

`api` is sugar: it builds the `execute` JS from argv (method, path, query, body JSON-encoded via `json.dumps`, never string-spliced) and calls the same path as `js`. So there is one transport path.

## 2. Module map (sections of the one file)

1. constants and `CfmcpError`
2. `store`: load/save credentials (0600, atomic rename)
3. `http`: `request()` wrapper with User-Agent, JSON, SSE parsing
4. `oauth`: discovery, DCR, PKCE, authorize URL, loopback listener, paste fallback, token exchange, refresh
5. `mcp`: initialize session, `call_tool()`
6. `cli`: argparse, subcommands, output contract
7. `main()`

Tests and fake server live outside the program: `tests/fake_cf.py`, `tests/test_cfmcp.py`.

## 3. Data shapes

Credential file: `$XDG_CONFIG_HOME/cfmcp/credentials.json` (fallback `~/.config/cfmcp/`), dir 0700, file 0600. Override path with `CFMCP_CREDENTIALS`.
```json
{
  "version": 1,
  "issuer": "https://mcp.cloudflare.com",
  "client_id": "dcr-issued-id",
  "redirect_uri": "http://127.0.0.1:53121/cb",
  "access_token": "...",
  "refresh_token": "...",
  "expires_at": 1764600000,
  "scope": "offline_access user:read ..."
}
```
Config: none. Only env vars: `CFMCP_BASE` (default `https://mcp.cloudflare.com`, tests point it at the fake), `CFMCP_CREDENTIALS`, `CFMCP_SCOPES` (default scope list). No config file: a reader audits fewer branches.

Error type:
```python
class CfmcpError(Exception):
    def __init__(self, msg: str, code: int = 1, detail: dict | None = None): ...
```
`main()` catches it, writes `{"error": msg, **detail}` to stderr, exits `code`. `detail` is scrubbed by `redact()` before printing.

Output contract: tool result `content[0].text` is parsed as JSON if possible and re-emitted compact (`--pretty` to indent); otherwise printed raw. `isError: true` from the tool maps to exit 1.

## 4. Signatures (bodies: not implemented)

```python
UA = "cfmcp/0.1 (+https://github.com/gui-wf/cfmcp)"
DEFAULT_SCOPES = "offline_access user:read account:read zone.read zone.write dns.read dns.write"

def redact(obj): raise NotImplementedError          # replaces *token*, code, code_verifier values with "***"
def cred_path() -> Path: raise NotImplementedError
def load_creds() -> dict | None: raise NotImplementedError
def save_creds(c: dict) -> None: raise NotImplementedError  # write tmp 0600, os.replace

def http(method, url, *, json_body=None, form=None, headers=None, timeout=60) -> tuple[int, dict, bytes]:
    raise NotImplementedError                        # always sets UA; never raises on 4xx
def parse_sse(raw: bytes) -> list[dict]: raise NotImplementedError

def discover(base) -> dict: raise NotImplementedError        # GET /.well-known/oauth-authorization-server
def register_client(meta, redirect_uri) -> str: raise NotImplementedError   # DCR, auth method none
def pkce_pair() -> tuple[str, str]: raise NotImplementedError  # secrets.token_urlsafe(64), S256
def authorize_url(meta, client_id, redirect_uri, scopes, state, challenge, resource) -> str: raise NotImplementedError
def wait_loopback(server, state, timeout=300) -> str: raise NotImplementedError     # returns code
def read_pasted_redirect(state) -> str: raise NotImplementedError                   # parses URL from stdin, checks state
def exchange_code(meta, client_id, code, verifier, redirect_uri, resource) -> dict: raise NotImplementedError
def refresh(creds) -> dict: raise NotImplementedError        # rotates refresh_token if a new one is returned
def access_token() -> str: raise NotImplementedError         # load, refresh if <60s left, save, return

class Mcp:
    def __init__(self, base, token): raise NotImplementedError
    def initialize(self) -> None: raise NotImplementedError   # protocolVersion 2025-06-18, keeps Mcp-Session-Id, sends notifications/initialized
    def call(self, tool: str, args: dict) -> dict: raise NotImplementedError   # on 401: refresh once, retry

def build_execute_js(method, path, query: dict, body) -> str: raise NotImplementedError
def cmd_login(a), cmd_logout(a), cmd_status(a), cmd_api(a), cmd_js(a), cmd_search(a), cmd_docs(a), cmd_probe(a): ...
def main(argv=None) -> int: raise NotImplementedError
```

## 5. Login, refresh, headless

1. `discover(CFMCP_BASE)`; resource = protected-resource metadata `resource` (fallback `<base>/mcp`).
2. Bind `http.server` on `127.0.0.1:0` (RFC 8252 loopback, IP literal not `localhost`). redirect = `http://127.0.0.1:<port>/cb`.
3. DCR each login (client ids are cheap; avoids stale port mismatch). Stored for refresh.
4. PKCE S256 + 32-byte `state`. Build URL with `resource` (RFC 8707).
5. If `--no-browser`, or `webbrowser.open` returns False, or no `DISPLAY`/`WAYLAND_DISPLAY` on Linux: print URL to stderr, and race two sources: loopback handler and stdin paste (thread reading a line). First valid `(code,state)` wins. This covers ssh with port forward and plain paste.
6. Exchange code, save. Print summary without tokens.
7. Every command calls `access_token()`: refresh when `expires_at - 60 < now`. Refresh failure with `invalid_grant` -> exit 3 "run cfmcp login". A 401 from MCP triggers one forced refresh and retry.

## 6. Test plan

`tests/fake_cf.py`: `ThreadingHTTPServer` on port 0 implementing well-known metadata, `/register`, `/authorize` (non-interactive: 302 straight to redirect_uri with code+state, so tests follow it with urllib), `/token` (checks PKCE verifier against stored challenge, `resource`, grant types, issues short tokens, rotates refresh), `/mcp` (requires Bearer + session id after initialize, answers JSON or SSE by toggle, implements `execute` by recording the JS it got and returning canned result, `search`, `docs`). It rejects requests without the cfmcp UA with 403, mirroring the real one.

Cases (unittest):
- full login with a fake browser opener that GETs the authorize URL; credential file 0600, contains no unexpected fields.
- paste fallback: feed redirect URL via stdin; wrong state rejected.
- PKCE mismatch -> error, no file written.
- expiry: set `expires_at` past, call `api`, assert refresh hit and file updated atomically.
- refresh `invalid_grant` -> exit 3.
- 401 on mcp -> one refresh then retry; second 401 -> exit 3.
- SSE and plain JSON responses both parsed.
- `build_execute_js` with hostile path/body (quotes, `</script>`, backticks) produces JS where values are only JSON literals.
- output contract: stdout one JSON doc, tool `isError` -> exit 1.
- redaction: run every command with tokens set to a sentinel; assert sentinel never appears in stdout/stderr.
Never contacts the real network (base env var points at fake; a test asserts no socket to non-loopback via a guard in the opener).

## 7. Flake layout

```
flake.nix  LICENSE (MIT, Guilherme Fontes)  README.md  cfmcp.py  tests/{fake_cf.py,test_cfmcp.py}
```
- `packages.default`: `python3Packages.buildPythonApplication` with `format = "other"` or simply `writeScriptBin` wrapping `python3 cfmcp.py`; no deps.
- `apps.default`: points at it.
- `devShells.default`: python3.
- `checks.default`: runCommand `python3 -m unittest discover tests` (sandbox allows loopback).
Systems via a small `forAllSystems` over nixpkgs lib, no flake-utils input.

## 8. Security notes

- Tokens never printed; `redact()` on every error detail; `status` shows expiry and scopes only.
- File 0600 in 0700 dir, written via tmp + `os.replace`; refuse to read if group/other readable (warn and exit 3).
- Loopback listener bound to 127.0.0.1 only, accepts one request on `/cb`, checks `state` with `hmac.compare_digest`, closes after.
- PKCE always; public client, no secret to leak.
- `api` encodes all user values via `json.dumps` into the JS; `js` is trusted caller input by design (it runs in Cloudflare's sandbox with the user's token, same power as `api`).
- Scopes default narrow; widening is explicit via `--scopes`.
- `probe` sends the token only to api.cloudflare.com over TLS, reports status code, never body headers with tokens.
- Agent use: the token grants account write. Document running agents with a scope-limited login.

## 9. Rationale and rejected alternatives

- Resource verbs (`dns add`, `zone list`): rejected; each one is code to audit and drifts from the API. `api METHOD PATH` plus `search` over the OpenAPI spec covers everything.
- Calling api.cloudflare.com directly with the token: rejected as a dependency; audience binding unverified. Kept only as `probe`.
- Config file / profiles: rejected; env vars suffice, multiple accounts via `CFMCP_CREDENTIALS`.
- Keyring / secret-service storage: rejected; non-stdlib, absent on headless boxes. 0600 file like gh/wrangler.
- Reusing a persisted DCR client across logins: rejected; port changes each time, fresh registration is simpler.
- A real MCP client library or `requests`: rejected by stdlib constraint and audit goal.
- Device code flow: not offered by the server; paste fallback fills the headless gap.
- Multiple files/package: rejected; one file is the audit unit. Tests separate so the program stays small.
