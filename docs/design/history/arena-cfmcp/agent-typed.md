# cfmcp design sketch: typed, agent-first (BET: typed commands over a generic layer)

Text rule note: this repo bans double hyphens in all text, so the CLI has NO long flags.
Options are `key=value` words and single-dash shorts (-n dry-run, -j json). See rationale R1.

## 1. Usage examples

    $ cfmcp login
    Open this URL in a browser (listening on 127.0.0.1:53211):
    https://mcp.cloudflare.com/authorize?response_type=code&client_id=...
    (waiting; or paste the final redirect URL here)
    logged in: scopes=dns.read dns.write zone.read zone.write account.read user.read offline_access expires=3600s
    $ cfmcp login scopes=dns.write,zone.read     # narrower grant
    $ cfmcp login headless                       # never opens a browser or binds a port; prints URL, reads pasted redirect from stdin
    $ cfmcp whoami
    {"ok":true,"data":{"user":"g@x.pt","scopes":["dns.write",...],"expires_in":2711,"auth":"mcp"}}
    $ cfmcp logout

    $ cfmcp zones                                 # table on a tty, JSON when piped
    ID        NAME          STATUS  ACCOUNT
    9f3c...   example.com   active  Guilherme
    $ cfmcp zones -j                              # force JSON

    $ cfmcp dns list example.com type=A name=www
    $ cfmcp dns add example.com A www 203.0.113.7 ttl=300 proxied=false
    $ cfmcp dns upsert example.com CNAME app target.pages.dev proxied=true   # idempotent; name is relative or FQDN
    $ cfmcp dns upsert example.com TXT _acme "hello" -n                      # dry-run: shows plan, sends no write
    {"ok":true,"data":{"action":"create","dry_run":true,"record":{...},"request":{"method":"POST","path":"/zones/9f3c.../dns_records","body":{...}}}}
    $ cfmcp dns rm example.com A www 203.0.113.7  # selector must match exactly 1 record, else error AMBIGUOUS
    $ cfmcp dns rm example.com id=ab12...         # by id
    $ cfmcp dns rm example.com A www all          # explicit multi-delete

    $ cfmcp accounts
    $ cfmcp d1 list ; cfmcp d1 query mydb "select 1"   # phase 2
    $ cfmcp pages list                                  # phase 2

    Generic layer (escape hatch, same auth, same output contract):
    $ cfmcp api GET /zones query.name=example.com
    $ cfmcp api POST /zones/ID/dns_records body='{"type":"A",...}'
    $ cfmcp search 'Object.keys(spec.paths).filter(p=>p.includes("dns"))'
    $ cfmcp exec 'async()=>cloudflare.request({method:"GET",path:"/user"})'
    $ cfmcp docs "how do I set a page rule"
    $ cfmcp tools                                       # lists MCP tools (initialize + tools/list)
    $ cfmcp probe                                       # optional: does the token work on api.cloudflare.com/client/v4/user/tokens/verify

Exit codes: 0 ok, 1 api/user error, 2 usage, 3 not logged in or refresh failed (agent should run login), 4 ambiguous selector, 5 network.

## 2. Module map (single package `cfmcp/`, stdlib only)

    cfmcp/
      __main__.py     entry, calls cli.main
      cli.py          word/kv parser, dispatch table, output rendering choice
      oauth.py        discovery, DCR, PKCE, authorize URL, loopback listener, code exchange, refresh
      store.py        credential file read/write (0600, atomic), locking
      mcp.py          streamable HTTP client: initialize, session id, tools/call, SSE parse
      cf.py           generic layer: CF.request(method,path,query,body) -> builds JS, runs `execute`, unwraps result
      resources/
        zones.py accounts.py dns.py d1.py pages.py   typed commands, only call cf.request
      resolve.py      name->id (zone by name, account by name), record selectors, cache
      output.py       envelope, table rendering, redaction
      errors.py       CfmcpError hierarchy with code and exit status
      http.py         urllib wrapper: User-Agent, timeout, retries, redaction of logs
    tests/
      fake_server.py  in-process http.server: discovery, /register, /authorize (auto redirects), /token, /mcp, fake CF state
      test_*.py       unittest
    flake.nix  README.md  LICENSE (MIT, Guilherme Fontes)

Dependency direction: cli -> resources -> cf -> mcp -> oauth/store -> http. Resources never touch http.

## 3. Data shapes

Credential file: $XDG_STATE_HOME/cfmcp/credentials.json (fallback ~/.local/state/cfmcp), mode 0600, dir 0700, override env CFMCP_HOME.

    {
      "version": 1,
      "issuer": "https://mcp.cloudflare.com",
      "resource": "https://mcp.cloudflare.com/mcp",
      "client": {"client_id": "...", "redirect_uris": ["http://127.0.0.1/cb"], "registered_at": 1796000000},
      "token": {"access_token": "...", "refresh_token": "...", "expires_at": 1796003600, "scope": "dns.write ...", "token_type": "Bearer"},
      "endpoints": {"authorize": "...", "token": "...", "register": "..."}   // cached discovery
    }

Config (optional, $XDG_CONFIG_HOME/cfmcp/config.json, all keys optional): {"default_account": "name or id", "default_output": "json|table", "base_url": "https://mcp.cloudflare.com", "user_agent": "..."}. Env overrides: CFMCP_BASE (the fake server uses this), CFMCP_HOME, CFMCP_ACCOUNT, CFMCP_NO_BROWSER=1.

Error type:

    class CfmcpError(Exception):
        code: str        # NOT_LOGGED_IN, REFRESH_FAILED, SCOPE_MISSING, NOT_FOUND, AMBIGUOUS, API_ERROR, USAGE, NETWORK, PROTOCOL
        message: str
        exit: int
        details: dict    # cf errors array, candidates for AMBIGUOUS, missing scope hint
        hint: str|None   # imperative next command, e.g. "run: cfmcp login scopes=dns.write"

Output contract (stdout is ONLY the envelope or table; progress and prompts go to stderr):

    success: {"ok":true,"data":<object|array>,"meta":{"count":N,"dry_run":false}}
    failure: {"ok":false,"error":{"code":"AMBIGUOUS","message":"...","details":{...},"hint":"..."}}

JSON is default when stdout is not a tty or -j; table otherwise. Key order stable, arrays sorted by name then id. Tokens are never emitted anywhere (redaction filter on every string leaving output.py and http logging).

## 4. Signatures (bodies not implemented)

    # oauth.py
    def discover(base: str) -> dict: raise NotImplementedError
    def register_client(meta: dict, redirect_uri: str) -> dict: raise NotImplementedError   # RFC 7591, auth method none
    def make_pkce() -> tuple[str, str]: raise NotImplementedError                          # verifier, S256 challenge (RFC 7636)
    def build_authorize_url(meta, client_id, redirect_uri, scopes, state, challenge, resource) -> str: raise NotImplementedError  # resource= RFC 8707
    def wait_for_redirect(port_listener, state, timeout) -> dict: raise NotImplementedError
    def parse_pasted_redirect(text: str, state: str) -> dict: raise NotImplementedError    # accepts full URL or bare code
    def exchange_code(meta, client, code, verifier, redirect_uri, resource) -> dict: raise NotImplementedError
    def refresh(meta, client, refresh_token, resource) -> dict: raise NotImplementedError  # handles rotated refresh_token
    def login(scopes: list[str], headless: bool, stdin, stderr) -> None: raise NotImplementedError

    # store.py
    def load() -> dict | None: raise NotImplementedError
    def save(cred: dict) -> None: raise NotImplementedError          # write temp 0600 + rename; flock
    def access_token(now: float | None = None) -> str: raise NotImplementedError   # refresh if expires_at - 60 < now, under flock

    # mcp.py
    class McpSession:
        def __init__(self, base: str, token_provider): ...
        def initialize(self) -> None: raise NotImplementedError      # protocolVersion 2025-06-18, notifications/initialized
        def call_tool(self, name: str, args: dict) -> object: raise NotImplementedError
        def list_tools(self) -> list: raise NotImplementedError
    def parse_sse_or_json(body: bytes, content_type: str, want_id: int) -> dict: raise NotImplementedError

    # cf.py
    def request(method: str, path: str, query: dict | None = None, body: object | None = None, session=None) -> object: raise NotImplementedError
    def paginate(path: str, query: dict, session=None) -> list: raise NotImplementedError   # follows result_info page/total_pages

    # resolve.py
    def zone_id(session, name_or_id: str) -> str: raise NotImplementedError
    def account_id(session, name_or_id: str | None) -> str: raise NotImplementedError
    def fqdn(zone: str, name: str) -> str: raise NotImplementedError                        # "@" and "" mean apex; relative -> FQDN
    def select_records(records: list, type: str|None, name: str|None, content: str|None, id: str|None) -> list: raise NotImplementedError

    # resources/dns.py
    def plan_upsert(existing: list, want: dict) -> dict: raise NotImplementedError   # pure; action in {create, update, noop}
    def cmd_list(ctx, args) -> object: raise NotImplementedError
    def cmd_add(ctx, args) -> object: raise NotImplementedError
    def cmd_upsert(ctx, args) -> object: raise NotImplementedError
    def cmd_rm(ctx, args) -> object: raise NotImplementedError

    # cli.py
    def parse(argv: list[str]) -> Command: raise NotImplementedError       # words, key=value, -n -j
    def main(argv=None) -> int: raise NotImplementedError

Key idea: `cf.request` compiles to a tiny JS string `async()=>cloudflare.request({method,path,query,body})` with all values JSON-embedded (json.dumps, no string concatenation of user text), calls MCP `execute`, and unwraps the returned JSON. Typed commands are therefore thin: path + body construction + result shaping.

## 5. Login, refresh, headless flow

Login: discover (/.well-known/oauth-authorization-server, protected-resource) -> reuse stored client_id if redirect scheme still valid else DCR (public client, none, redirect http://127.0.0.1:PORT/cb; RFC 8252 loopback, port chosen by bind(0) BEFORE registering so the URI is exact) -> PKCE S256 + 32-byte state -> URL with resource param -> try webbrowser.open unless headless/CFMCP_NO_BROWSER or no DISPLAY/WAYLAND_DISPLAY -> always print URL to stderr -> wait on listener AND stdin concurrently (select/thread); first valid wins -> state check -> code exchange -> save 0600.
Headless: no listener needed when `headless`; redirect URI still http://127.0.0.1:PORT/cb (registered with a fixed fallback port 8976-style value), user opens URL on any machine, the browser fails to load the redirect, user pastes the address-bar URL back. Same parser handles bare `code=` strings. Stdin must be a tty or piped; with neither, exit 3 with the URL in the error hint.
Refresh: every command calls store.access_token(); if expires within 60s, take flock, re-read file (another process may have refreshed), refresh_token grant with resource, persist rotated refresh token atomically BEFORE use. invalid_grant -> delete token, raise REFRESH_FAILED (exit 3, hint: cfmcp login). A 401 from MCP triggers exactly one forced refresh and retry.
Scope upgrade: a tool error mentioning missing permission maps to SCOPE_MISSING with hint listing `cfmcp login scopes=...` including union of current plus needed (map of command -> scopes lives in resources).
Probe: `cfmcp probe` tries GET api.cloudflare.com/client/v4/user/tokens/verify with the bearer; reports works/doesnt. Nothing else depends on it; if later it works, cf.request may add a direct-transport branch behind the same signature.

## 6. Test plan (unittest, no network, no real authorize)

fake_server.py (ThreadingHTTPServer on 127.0.0.1:0) implements: both well-known docs, POST /register (validates redirect, auth method none), GET /authorize (validates PKCE params, state, resource; replies 302 to the redirect_uri with code, driven by the test via urllib without following redirects, so no browser), POST /token (verifies code_verifier against stored challenge, issues access with short expires_in, rotating refresh tokens, invalid_grant on reuse), POST /mcp (initialize, Mcp-Session-Id check, tools/list, tools/call execute: tiny interpreter that regexes the embedded JSON of cloudflare.request and serves an in-memory zones/dns_records store with pagination; alternates JSON and SSE responses; 403 on default Python-urllib User-Agent; 401 on expired token).
Cases: PKCE vector from RFC 7636 appendix B; discovery and DCR; full login via loopback with test acting as browser; headless paste (full URL, bare code, wrong state rejected); token file mode 0600 and atomic; refresh near expiry, rotation, concurrent refresh with two processes (flock) yields one refresh call; invalid_grant path; 401 retry once; SSE vs JSON parsing; zone name->id incl. not found and ambiguous; dns plan_upsert pure table tests (create/update/noop, proxied/ttl drift, apex, FQDN normalisation); upsert idempotency end to end (second run noop, zero writes counted by fake); dry-run issues zero POST/PUT/DELETE; rm ambiguity; pagination; output contract (stdout parses as one JSON doc, no token substring in stdout/stderr, checked against fake-issued tokens); no "--" or em dash in help text (grep test).
Flake checks: `checks.default` runs python -m unittest discover in a sandbox (loopback allowed in Nix sandbox). Real-endpoint smoke test is a manual script, never in checks.

## 7. Flake layout

    flake.nix: inputs nixpkgs only. outputs per system:
      packages.default = python3.pkgs.buildPythonApplication { pname="cfmcp"; format="pyproject"; src=./.; nativeBuildInputs=[setuptools]; doCheck=false; meta.license=mit; mainProgram="cfmcp"; }
      apps.default = { type="app"; program = "${packages.default}/bin/cfmcp"; }
      devShells.default = mkShell { packages = [ python3 ]; }
      checks.default = runCommand "cfmcp-tests" { nativeBuildInputs=[python3]; } "cd ${./.} && python -m unittest discover -s tests && touch $out"
    pyproject.toml with [project.scripts] cfmcp = "cfmcp.cli:main". No third-party deps at all.

## 8. Security notes

Credentials 0600 in 0700 dir, atomic write, never logged; redaction on all output paths. Tokens are never taken as CLI arguments (visible in ps); no env-var token injection in v1. Loopback listener binds 127.0.0.1 only, single-shot, validates state (constant-time compare), times out (300s), serves a static "you can close this tab" page, never reflects query values. PKCE S256 mandatory; resource param (RFC 8707) so the token is audience-bound. Request `offline_access` only when refresh desired (default yes), and minimal scopes by default: login default = account.read zone.read dns.read user.read offline_access; write scopes are opt-in per `scopes=` or auto-suggested by SCOPE_MISSING hint. This is least privilege and is deliberate. Mutating commands print what they did; `dns rm` multi-match refuses without `all`. JS injection: user data only enters execute code via json.dumps of a literal object, never concatenated; `cfmcp exec` is the explicit raw path. TLS verification always on; no redirect following to other hosts for API calls. Public-client DCR means client_id is not secret; stored anyway to avoid registration churn. Logout deletes the file (best effort revoke if /revoke is advertised).

## 9. Rationale and rejected alternatives

R1 No long flags: the project text rule bans double hyphens, so argparse-style `--dry-run` is out; key=value and bare words also read well for agents (`ttl=300`). Rejected: custom single-dash long flags (`-dry-run`, ambiguous with bundling).
R2 Typed commands over a generic `execute` layer, not typed-only: agents finish in one command for 90% of tasks, and `api`/`exec` cover the rest with the same auth and envelope. Rejected: only a generic `api` command (agent must know Cloudflare paths, ID lookups, pagination, idempotency); rejected: separate HTTP clients per resource (duplicates auth and breaks if the token is audience-bound).
R3 Everything goes through MCP `execute`, because direct api.cloudflare.com use is unverified. `probe` leaves the door open without a dependency.
R4 Idempotent upsert is a pure planner plus a thin writer, so dry-run is the same code path minus the write. Rejected: separate dry-run implementation (drifts).
R5 Name->id resolution inside commands (zone names, account names, relative record names) removes the lookup round-trip agents otherwise waste. Cache only inside one process; no on-disk cache (staleness).
R6 Envelope JSON with stable codes and an imperative `hint`, tty-aware tables for humans. Rejected: free-text errors, NDJSON streams (single object easier for agents to parse).
R7 Least-privilege default scopes with hint-driven upgrade. Rejected: requesting every scope (a leaked file would be full account control).
R8 stdlib only and one package: urllib, http.server, json, hashlib, secrets, fcntl. Rejected: requests, authlib, the official mcp SDK (dependency weight, Nix closure, and none are needed).
R9 Concurrent login listener and stdin paste, first wins, so the same command works on a laptop and over ssh without a mode switch (headless is just a hint to skip browser and listener).
R10 Phase 2 (d1, pages) ships after dns/zones/accounts because it only adds resource modules; nothing in the core changes.
