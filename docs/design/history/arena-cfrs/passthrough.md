# cfrs, Shape A: MCP passthrough (one transport)

Binary `cf`. Every API call is one MCP `tools/call execute` against https://mcp.cloudflare.com/mcp. There is no REST client in the crate.

Probed read-only on 1 Dec 2026 (tagged [P]); everything else from the brief is tagged [B]; guesses are tagged [U] (unverified).

## 0. Probe findings that shape the design

- [P] `execute` returns `result.content[0].text`. A returned JS object is pretty-printed JSON text. A returned CF envelope keeps `result, result_info, success, errors, messages`.
- [P] A thrown JS error gives `isError:true` and text `Error: boom`. A refused API call is an `Error` whose message embeds status, ray id and the CF error JSON in prose: `Cloudflare API error: GET /user/tokens returned HTTP 403 (Ray ID ...)\n\n{...json...}\n\nNo OAuth scope covers this endpoint, ... Connect with an API token that has one of these permissions instead...`. The caught error object has no `status` field (`Object.keys(e)` is `[]`). So failures arrive as prose, and the client must either parse prose or catch inside the JS (see 3.3, the wrapper).
- [P] `search` runs JS over `spec`; each operation has `x-api-token-group` (display names such as `"DNS Write"`) and the tool text says "OAuth scopes have the same names". The mapping from "DNS Write" to the OAuth scope id `dns.write` is [U]: probably a normalisation plus an exception table. Step one of implementation: diff the groups against `scopes_supported`.
- [P] The MCP error for "no OAuth scope covers this endpoint" is a distinct, parseable sentence. That is the signal for the AUTH_SCOPE_UNAVAILABLE code (the endpoint can never be reached with OAuth; hint is "mint a token, see below").
- [B] Access token is not accepted on api.cloudflare.com. This is the argument for shape A: the MCP is the only door, so a second transport would be dead code for the OAuth credential.

## 1. Usage (human and agent)

```
$ cf login
Open this URL (browser opened):
  https://mcp.cloudflare.com/authorize?response_type=code&client_id=...&scope=offline_access+user%3Aread+account%3Aread+zone.read+dns.read&...
Waiting for the browser on 127.0.0.1:53811 ... ok
Logged in. Scopes: account:read dns.read offline_access user:read zone.read   (expires in 59m, refresh on)

$ cf login --headless --scope dns.write
Open this URL on any device:
  https://mcp.cloudflare.com/authorize?...&redirect_uri=http%3A%2F%2F127.0.0.1%3A53811%2Fcallback&...
After approving, the browser will fail to load 127.0.0.1. Paste the full address bar URL here:
> http://127.0.0.1:53811/callback?code=...&state=...
Logged in. Scopes: ... dns.write

$ cf whoami
account  Guilherme's Account (a1b2...)   scopes 6   token expires 41m (refresh ok)
zones    abicoca.pt  spirivia.com  gui.wf

$ cf zones
ID                                NAME         STATUS
55902e6e7b2ae66965f22c3cd642c8c9  abicoca.pt   active

$ cf api GET /zones --query name=abicoca.pt --jq '.result[0].id'
55902e6e7b2ae66965f22c3cd642c8c9

$ cf api POST /zones/55902e6e.../dns_records --data '{"type":"A","name":"x.abicoca.pt","content":"192.0.2.1","proxied":false}'
{"success":true,"result":{"id":"9f...","name":"x.abicoca.pt",...}}     # exit 0

$ cf api POST /zones/55902e6e.../dns_records --data @rec.json     # with only dns.read
error[auth.scope_missing]: HTTP 403 on POST /zones/{zone_id}/dns_records needs scope dns.write (granted: dns.read)
hint: cf login --add-scope dns.write                               # exit 3

$ cf api GET /user/tokens
error[auth.no_oauth_scope]: no OAuth scope covers GET /user/tokens
hint: cf token mint --scope-group "API Tokens Read" --ttl 1h --run -- <cmd>     # exit 3

$ cf scopes --for POST /zones/{zone_id}/dns_records
dns.write   (spec group: "DNS Write")  granted: no

$ cf search 'Object.keys(spec.paths).filter(p=>p.includes("d1")).slice(0,5)'
["/accounts/{account_id}/d1/database", ...]

$ cf docs "how to add a CNAME flattening record"
(top 3 chunks as text, each with its source URL)

$ cf exec --file task.js --arg zone=abicoca.pt        # arbitrary execute JS; args arrive as a JSON const `args`, never spliced
$ cf login --add-scope d1.write                       # union with current scopes, one click
$ cf logout                                           # delete local creds (no revoke endpoint known [U])
```

Agent mode: `--json` (or non-tty stdout, or `CF_OUTPUT=json`) makes stdout one JSON document and errors a one-line JSON on stderr:
`{"ok":false,"error":{"code":"auth.scope_missing","message":"...","hint":"cf login --add-scope dns.write","exit":3,"details":{"need":["dns.write"],"have":["dns.read"],"status":403,"ray":"a635..."}}}`.

## 2. Data model

Paths via `directories`: config `~/.config/cf/`, credentials `~/.local/share/cf/` (dir 0700, files 0600). `CF_HOME` overrides both (tests).

credentials.json (one file, atomic write, `credentials.lock` beside it):
```json
{ "v":1, "server":"https://mcp.cloudflare.com",
  "client":{"id":"...","registered_at":"..."},          // DCR result, kept; re-register on invalid_client
  "tokens":{"access":"...","refresh":"...","expires_at":"2026-12-01T10:00:00Z"},
  "granted_scopes":["offline_access","user:read","account:read","dns.read","dns.write"],
  "account_id":"a1b2..." }
```
Scopes: `granted_scopes` comes from the token response `scope` field if present, else from what was requested [U: confirm the /token response echoes scope]. Default login scopes: `offline_access user:read account:read zone.read dns.read`. Writes are opt-in per task.
Config (optional, config.toml): `account_id`, `output`, `server` (for tests). No secrets.
Session: MCP `Mcp-Session-Id` is per process, never stored (an initialize is one cheap POST; storing it adds staleness for nothing).
Minted API tokens (cf token mint) are never stored (see 4.5).

Error type: `CfError { code: Code, message, hint: Option<String>, details: Value }`, `exit()` by code class: usage 2, auth 3, api 1, transport/protocol 4, rate/limit 5.
Codes: `usage.*`, `auth.not_logged_in`, `auth.expired` (refresh invalid_grant), `auth.scope_missing`, `auth.no_oauth_scope`, `api.http`, `api.js` (execute threw something not an API error), `net.*`, `mcp.protocol`.

## 3. Module map (Rust)

```
src/main.rs        clap derive, dispatch, error rendering
src/cli.rs         Cli, Cmd enums
src/error.rs       CfError, Code, Hint
src/paths.rs       Paths
src/store.rs       CredStore (0600, flock, atomic)
src/oauth/{mod,discover,dcr,pkce,loopback,paste,token}.rs
src/mcp.rs         McpClient (initialize, call_tool, SSE/JSON)
src/js.rs          the generator: request wrapper, input as JSON const
src/api.rs         Api: request(), scope detection, retry
src/scopes.rs      ScopeIndex (spec group name -> oauth scope), cached
src/render.rs      table/json/jq output
```

```rust
// error.rs
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Code { Usage, NotLoggedIn, Expired, ScopeMissing, NoOauthScope, ApiHttp, ApiJs, Net, Protocol }
pub struct CfError { pub code: Code, pub message: String, pub hint: Option<String>, pub details: serde_json::Value }
impl CfError { pub fn exit(&self) -> i32 { todo!() } pub fn to_json(&self) -> serde_json::Value { todo!() } }

// store.rs
pub struct Creds { pub server: String, pub client_id: String, pub access: SecretString, pub refresh: Option<SecretString>,
                   pub expires_at: time::OffsetDateTime, pub granted_scopes: BTreeSet<String>, pub account_id: Option<String> }
pub struct CredStore { path: PathBuf }
impl CredStore {
    pub fn open(p: &Paths) -> Result<Self, CfError> { todo!() }              // refuses group/other-readable files
    pub fn load(&self) -> Result<Option<Creds>, CfError> { todo!() }
    pub fn save(&self, c: &Creds) -> Result<(), CfError> { todo!() }         // tmp 0600 + fsync + rename
    pub fn with_lock<T>(&self, f: impl FnOnce(&Self) -> Result<T, CfError>) -> Result<T, CfError> { todo!() }
}

// oauth
pub struct Meta { pub authorize: Url, pub token: Url, pub register: Url, pub scopes_supported: Vec<String> }
pub async fn discover(server: &Url) -> Result<Meta, CfError> { todo!() }
pub async fn register(meta: &Meta, redirect: &Url) -> Result<String, CfError> { todo!() }
pub struct Pkce { pub verifier: SecretString, pub challenge: String, pub state: String }
pub enum LoginMode { Browser, Headless }
pub async fn login(mode: LoginMode, want: &BTreeSet<String>, st: &CredStore) -> Result<Creds, CfError> { todo!() }
pub async fn refresh(c: &Creds, meta: &Meta) -> Result<Creds, CfError> { todo!() }
pub async fn fresh_access(st: &CredStore) -> Result<Creds, CfError> { todo!() }   // lock, re-read, refresh if <120s left, save, unlock

// mcp.rs
pub struct McpClient { http: reqwest::Client, base: Url, sid: Option<String>, next_id: u64 }
impl McpClient {
    pub async fn connect(base: &Url, access: &SecretString) -> Result<Self, CfError> { todo!() }   // initialize + notifications/initialized
    pub async fn call_tool(&mut self, name: &str, args: serde_json::Value) -> Result<ToolOut, CfError> { todo!() }
}
pub struct ToolOut { pub is_error: bool, pub text: String }

// js.rs: the only place JS is produced
pub struct ApiReq { pub method: Method, pub path: String, pub query: BTreeMap<String,String>, pub body: Option<Value>, pub headers: BTreeMap<String,String> }
pub fn request_js() -> &'static str { todo!() }        // CONSTANT source text. Input comes via the `args` object below
pub fn exec_args(req: &ApiReq) -> serde_json::Value { todo!() }   // {"code": CONST, ...}

// api.rs
pub struct Api { mcp: McpClient, creds: Creds }
impl Api {
    pub async fn open() -> Result<Self, CfError> { todo!() }
    pub async fn request(&mut self, r: &ApiReq) -> Result<Value, CfError> { todo!() }
    pub async fn search(&mut self, js: &str) -> Result<Value, CfError> { todo!() }
    pub async fn docs(&mut self, q: &str) -> Result<String, CfError> { todo!() }
}
```

### 3.1 How inputs reach JS without splicing
The `execute` tool takes only `{code}` (a string) [P, tool schema from `list`]. There is no separate args channel [U: confirm the full schema], so the safe form is: the generator emits `const args = <JSON literal>;` where the literal is serde_json's output of the whole request, and the program text around it is a constant. serde_json escapes quotes, backslashes, control chars; two extra rules are needed because JSON is not quite a JS subset in a string context: escape U+2028/2029 (legal JSON, historically illegal JS) and `</script>`-style sequences are irrelevant here. Test: a property test that feeds adversarial strings (`"`, `\`, `` ` ``, `${}`, `*/`, newline, U+2028, `__proto__`) through `exec_args` and runs the result in a JS parser (via `boa_engine` in dev-dependencies) asserting the parsed `args` equals the input, and the program AST outside the literal is byte-identical.

### 3.2 Constant wrapper (sketch of intent, not final code)
```js
async () => {
  const a = /*ARGS*/;
  try {
    const r = await cloudflare.request({method:a.method, path:a.path, query:a.query, body:a.body, headers:a.headers});
    return {ok:true, r};
  } catch (e) { return {ok:false, status: (String(e.message).match(/returned HTTP (\d+)/)||[])[1], ray: ..., msg: String(e.message)}; }
}
```
The catch lets the client always get a structured envelope, so the Rust side parses one JSON shape and only falls back to prose parsing for `status`/ray/body. [P] shows thrown errors carry the structure only as prose; the in-JS regex is the price, and one test pins the sentence format so a wording change fails loudly.

### 3.3 Scope diagnosis
On `status in (401,403)` with CF error code 9109 or the "No OAuth scope covers" sentence: if sentence present, `no_oauth_scope` with the groups listed in the message ("Connect with an API token that has one of these permissions"); else `scope_missing`. To name the scope: `search` the spec for `(method, path template)` and read `x-api-token-group`, map through `ScopeIndex` (cached at `~/.local/share/cf/scopes.json`, keyed by spec fingerprint), diff against `granted_scopes`. Path template matching: replace `/[0-9a-f]{32}` segments by the matching `{param}`; do it inside the search JS (one call, input JSON-encoded) so no spec is downloaded to the client.

## 4. Flows

### 4.1 Login (browser)
1. `discover` (GET /.well-known/oauth-authorization-server, send User-Agent `cf/<ver> (+github.com/gui-wf/cfrs)`).
2. Bind `127.0.0.1:0` first, then DCR `register` with `redirect_uris:[http://127.0.0.1:<port>/callback]` (RFC 8252 loopback; port must be known before registering). Reuse the stored client only if the port is not part of its registered redirect (so: fresh DCR per login, ~1 POST; simpler than caching, matches RFC 7591 cheapness) [U: whether CF accepts a port-flexible loopback redirect for a stored client].
3. PKCE S256 (RFC 7636), `state` random 128 bit, `resource=https://mcp.cloudflare.com/mcp` on both /authorize and /token (RFC 8707).
4. Open browser via `open` crate (XDG; fail soft to printing the URL). Listener accepts one request on /callback, checks `state` with constant-time compare, returns a small "you can close this tab" page, shuts down. 5-minute timeout.
5. /token with `code_verifier`; save; print scopes (never tokens).

### 4.2 Headless
Same URL, same redirect to 127.0.0.1:<port>, but no listener is relied on; stdin read in a race with the listener (SSH port-forward case still works). The user pastes the full failed-load URL or a bare code. Parse, check `state`, exchange. `cf login --headless` is chosen automatically when `$SSH_CONNECTION` is set and no `$DISPLAY`/`$WAYLAND_DISPLAY`. Agent variant: `cf login --headless --print-url` prints URL JSON, exits 0 with a pending file (state + verifier, 0600, 10 min TTL); `cf login --finish '<redirect-url>'` completes. This split matters since an agent cannot hold a prompt open across turns.

### 4.3 Refresh
`fresh_access` takes flock on credentials.lock, re-reads (another process may have refreshed), refreshes when under 120 s left, saves the rotated refresh token before releasing, so two concurrent `cf` processes yield one refresh. `invalid_grant` clears tokens and returns `auth.expired` with hint `cf login`. A 401 from /mcp triggers exactly one forced refresh and one retry.

### 4.4 Scope escalation
`cf login --add-scope X`: requested set = granted union X (CF consents on the full set; one click, the page shows the whole list). The new grant replaces the old tokens atomically, and only after /token succeeds, so a cancelled consent leaves the old session intact. `cf api` never escalates silently: a refusal prints the hint; the human or agent runs it. `--yes-scope` is deliberately absent; the click is the consent. Scope names are validated against `scopes_supported` first (typo gives `usage.unknown_scope` plus nearest matches).

### 4.5 Minting a real API token (the REST escape)
Because the OAuth token is MCP-only, anything that needs a plain bearer (terraform, curl, CI) uses `cf token mint --policy @p.json --ttl 1h [--run -- cmd]`. Requires `account-api-tokens.write`. The mint and the child process happen inside one `execute`: JS POSTs /accounts/{id}/tokens, uses the value in `fetch` inside the sandbox where the work can be done in JS, or (for `--run`) returns the value over the TLS channel into the child environment as `CLOUDFLARE_API_TOKEN` and never to stdout, a log, or disk; the token is DELETEd on child exit and has `expires_on` as backstop. Default is sandbox-only use (`cf exec` with `args.token`) because [B] says the value can stay inside it. Printing a minted token has no flag at all.

## 5. Security model and threats

| threat | mitigation |
|---|---|
| token printed or logged | `SecretString` (secrecy+zeroize) with redacting Debug; no `--token`, no env var for tokens; tracing filter drops Authorization; a test greps all output channels of every command against a canary token |
| creds readable by others | dir 0700, file 0600 via `OpenOptions::mode`, load refuses wider modes with a hint to chmod; atomic rename; lock file 0600 |
| CSRF / code injection into loopback | `state` check constant-time; bind 127.0.0.1 only; one request then close; PKCE S256 |
| JS injection via user input | inputs only as serde_json literal in a constant wrapper (3.1), adversarial test through a real JS parser |
| ambient privilege escalation: `account-api-tokens.write` can mint tokens beyond OAuth scopes [B] | `cf login --add-scope account-api-tokens.write` is refused without `--i-understand-token-minting`, printed text names the escalation; `cf whoami` flags it in red/`"escalation":true`; mint caps policies to the OAuth grant's resource set where derivable [U] |
| the passthrough runs arbitrary JS with the user's scopes | by design; the sandbox is Cloudflare's. `cf exec` shows the code hash; agent contexts are no worse than a token |
| stale scope claims hide a real denial | scope diagnosis is advisory; the server's refusal is the authority |
| redirect theft/other app on port | per-login random port plus state plus PKCE verifier bound to the process |
| UA 403 | fixed UA constant, tested against the fake which 403s empty/default UAs |
| shared account (Cloudflare-side audit) | calls are attributed to the OAuth client name `cf (cfrs)`, registered at DCR, visible in the dashboard authorised apps [U] |

## 6. Test plan

Fake server (`tests/fake/`, axum, in-process, random ports), speaking:
- `/.well-known/oauth-authorization-server`, `/register` (records redirect_uris, rejects non-loopback), `/authorize` (auto-approve to the redirect with code+state, or deny, or wrong-state), `/token` (PKCE verify, `resource` required, refresh rotation, `invalid_grant` on reused refresh, expires_in settable to 1 s).
- `/mcp`: initialize requires 2025-06-18, issues `Mcp-Session-Id`, rejects calls without it; `tools/list`; `tools/call` for `docs`, `search`, `execute`. Responds as SSE or JSON per a switch. 403s UAs not starting with `cf/`.
- `execute` fake runs the wrapper via an embedded JS engine (boa) against a stub `cloudflare.request` backed by an in-memory REST fake (zones, dns_records CRUD, /accounts/{id}/tokens POST/DELETE, scope table per operation, throwing the exact [P] sentence formats for 403 and 9109). This tests the real generator, not a mock of it.

Tests:
1. Login browser path (client plays the browser with reqwest); headless paste with full URL and bare code; wrong state rejected; deadline.
2. Refresh: expiry; two processes race, assert one /token refresh; reuse of rotated token rejected by fake leads to `auth.expired`.
3. Scope: GET with `dns.read`, POST needing `dns.write`: error code, hint text equals `cf login --add-scope dns.write`; then add-scope grants and POST succeeds; cancelled consent keeps old creds.
4. Errors: json mode shape snapshots (insta) per code and exit status.
5. Injection property test (3.1). Canary-token leak test. File mode test (0600/0700, refuses 0644).
6. Pinning test of the real wording: a `#[ignore]` live test (run manually) that does the [P] 403 and asserts the sentence the parser relies on.
7. Docs lint: grep help and README for em dashes and emojis.

## 7. Nix and crates

flake.nix: `rustPlatform.buildRustPackage` (`cargoLock.lockFile`), `packages.default`, `apps.default`, `checks.default` (cargo test with the fake, no network), `devShells.default` (rustc, clippy, rustfmt, rust-analyzer), overlay; `meta.license = mit`, `mainProgram = "cf"`; shell completions via clap_complete in postInstall. Use `-j4` and `--cores 4` caps in docs.
Crates: clap (derive), tokio (rt, macros), reqwest (rustls-tls, no openssl, stream for SSE), eventsource-stream or hand-rolled SSE (small), serde/serde_json, url, sha2+base64+getrandom (PKCE), secrecy+zeroize, fd-lock or rustix flock, tempfile (atomic), directories, open, thiserror, comfy-table, jaq or just a `--jq` via `jaq-core` [U], time. Dev: axum, boa_engine, insta, assert_cmd, proptest.

## 8. Where this shape loses, and what flips it

Loses:
1. Error fidelity: failures arrive as prose inside an Error [P]. The client pins a sentence format that CF can change. A direct REST client would get status, headers and `errors[]` as data.
2. Rate limits / retry-after / pagination headers are invisible; `result_info` is the only paging aid. 429 handling is guesswork [U].
3. Large payloads and binaries: Worker script upload (multipart), R2/KV bulk values, zone exports, log pulls must survive JSON text over MCP plus the sandbox's limits [U: output size cap, execution time limit, fetch limits]. Streaming does not exist.
4. Latency and a single point of failure: initialize + call per command, and if the MCP or sandbox is down, nothing works, including `cf zones`.
5. Sandbox is a hard ceiling: no tokens outside the sandbox without the mint path, which needs the riskiest scope.
6. The scope name map (display group vs scope id) is [U] and the main correctness risk of the "name the missing scope" promise.
7. Testing the real thing needs a JS engine in the fake; fidelity of the engine vs Cloudflare's sandbox is unproven.

Facts that would flip it to a REST-primary shape (B) or hybrid:
- CF accepting the OAuth access token on api.cloudflare.com (the [B] 400 changing), which makes the MCP a discovery-only tool and collapses the main reason for A.
- `execute` documented output cap below what real tasks return (Worker bundles, large zone lists), or per-call timeouts under the slow endpoints.
- Evidence that Cloudflare changes the error sentence format without notice (diff the live probe weekly).
- A structured error channel on execute (e.g. `structuredContent`, an `error.data`) which would remove loss 1.
- Hybrid trigger: if `cf token mint` becomes the common path (more than half of real tasks need a plain bearer), a REST transport with minted short-lived tokens beats paying MCP overhead per call.

Strongest argument for A, stated plainly: it is the only transport that works with a one-click credential today, it has one auth path, one error path, one test seam, and the scopes the user granted are exactly the scopes the server enforces, so "what the click allowed" and "what the call can do" cannot diverge. It also gets the entire API plus spec search for zero typed code, so nothing drifts when Cloudflare adds endpoints.
