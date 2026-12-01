# cfrs synthesis: MCP passthrough core, gated mint for interop

Binary `cf`. Every API call goes through one MCP `execute` call, using a constant JS wrapper and JSON-encoded input. The OAuth grant is the only credential cf keeps. Minting an ordinary API token is an explicit, separately consented path for tools that need a plain bearer (terraform, wrangler, curl). A few verbs are hand-typed (zones, dns). Everything else uses `cf api`.

Tags: [V] verified by probe on 1 Dec 2026, [U] unverified (step one of implementation probes or audits it).

## 1. Usage

```
$ cf login                                   # default: offline_access user:read account:read zone.read dns.read
$ cf login --headless --scope dns.write      # print URL, paste redirect URL (or bare code)
$ cf login --print-url --scope dns.write --json   # agent step 1: {"url":...,"pending":"p_3f.."}; exit 0
$ cf login --finish 'http://127.0.0.1:53811/callback?code=..&state=..'   # agent step 2
$ cf login --add-scope d1.write              # union with granted, one click; cancel keeps old session
$ cf whoami [--json]                         # account, scopes, expiry, "escalation": true if mint scope held
$ cf zones [--json]
$ cf dns list skyisnt.blue [--type A]
$ cf dns set skyisnt.blue lifeq-demo CNAME lifeq.pages.dev --proxied [--dry-run]
$ cf dns rm skyisnt.blue docs [--dry-run]    # non-tty needs --yes for DELETE
$ cf api GET /zones/{zone:skyisnt.blue}/dns_records --query type=A --jq '.result[].name'
$ cf api POST /accounts/{account}/d1/database --data '{"name":"x"}' [--dry-run]
$ cf scopes --for 'POST /zones/{zone_id}/dns_records'     # dns.write (group "DNS Write") granted: no
$ cf find "purge cache"                      # spec search by text: method, path, group, scope
$ cf search --code 'Object.keys(spec.paths).filter(p=>p.includes("d1"))'
$ cf docs "d1 time travel"
$ cf exec --file task.js --arg zone=abicoca.pt   # raw execute JS; args arrive as const `args`
$ cf token exec --perm "DNS Write" --zone skyisnt.blue --ttl 30m -- terraform apply
$ cf token list | cf token revoke <id>|--all-mine | cf token sweep
$ cf logout                                  # revokes cf-minted tokens, deletes local creds
```

Output: data on stdout. `--json` (also used when stdout is not a tty, or `CF_OUTPUT=json`) gives one JSON document. An error is a single JSON line on stderr:

```
{"ok":false,"error":{"code":"auth.scope_missing","message":"POST /zones/{zone_id}/dns_records needs dns.write","hint":"cf login --add-scope dns.write","exit":3,"details":{"need":["dns.write"],"have":["dns.read"],"status":403,"ray":"a63.."}}}
```

The hint is always a runnable next command. Exit codes: 0 ok, 1 api, 2 usage, 3 auth/scope/mint-denied, 4 net/protocol, 5 rate limit.

## 2. Data model

Paths: `$CF_HOME` if set, else XDG: `~/.config/cf/config.toml` (no secrets) and `~/.local/state/cf/` (dir 0700, files 0600, tmp + fsync + rename, flock on `cf.lock`).

- `credentials.json`: `{v, server, client:{id, redirect_port}, tokens:{access, refresh, expires_at}, granted_scopes, account_id, user}`
- `pending/<id>.json`: login state and PKCE verifier for the agent two-step. 10 min TTL.
- `minted.json`: ids, names, policies and expiry of minted tokens. It holds no values (see 5).
- `cache/scopes.json`: spec group name to OAuth scope, keyed by spec fingerprint.
- `config.toml`: `account`, `output`, `server` (tests), `[mint] max_ttl, allow_account_wide, deny_groups`.

The MCP session id is per process and never stored.

## 3. Module map

```
src/main.rs      ExitCode, dispatch, render error
src/cli.rs       clap derive: Cli, Cmd
src/error.rs     CfError, Code
src/store.rs     CredStore, Paths
src/oauth.rs     discover, register, Pkce, authorize_url, loopback, paste, exchange, refresh, fresh_access
src/mcp.rs       McpClient (initialize, call_tool, SSE|JSON)
src/js.rs        the ONLY JS producer: constant programs + JSON args literal
src/api.rs       Api: request, search, docs, exec (the one door every verb uses)
src/resolve.rs   {zone:name} / {account} placeholders
src/scopes.rs    ScopeIndex: (method, path) -> group -> oauth scope; diagnose refusals
src/mint.rs      Minter: MintPolicy check, mint+use+delete, sweep
src/cmd/{login,whoami,zones,dns,api,scopes,find,search,docs,exec,token}.rs
src/render.rs    table / json / jq
```

```rust
// error.rs
pub enum Code { Usage, NotLoggedIn, Expired, ScopeMissing, NoOauthScope, MintDenied, ApiHttp, ApiJs, RateLimited, Net, Protocol }
pub struct CfError { pub code: Code, pub message: String, pub hint: Option<String>, pub details: serde_json::Value }
impl CfError { pub fn exit(&self) -> u8 { todo!() } pub fn to_json(&self) -> serde_json::Value { todo!() } }

// store.rs
pub struct Creds { pub server: Url, pub client_id: String, pub access: SecretString, pub refresh: Option<SecretString>,
                   pub expires_at: OffsetDateTime, pub granted: BTreeSet<Scope>, pub account_id: Option<String> }
pub struct Scope(pub String);
pub struct CredStore { dir: PathBuf }
impl CredStore {
    pub fn open(p: &Paths) -> Result<Self, CfError> { todo!() }   // refuses modes wider than 0600/0700
    pub fn load(&self) -> Result<Option<Creds>, CfError> { todo!() }
    pub fn save(&self, c: &Creds) -> Result<(), CfError> { todo!() }
    pub fn locked<T>(&self, f: impl FnOnce(&Self) -> Result<T, CfError>) -> Result<T, CfError> { todo!() }
}

// oauth.rs
pub struct Meta { pub authorize: Url, pub token: Url, pub register: Url, pub scopes_supported: BTreeSet<String> }
pub enum LoginMode { Browser, Headless, PrintUrl, Finish(String) }
pub async fn discover(server: &Url) -> Result<Meta, CfError> { todo!() }
pub async fn login(mode: LoginMode, want: &BTreeSet<Scope>, st: &CredStore) -> Result<Creds, CfError> { todo!() }
pub async fn fresh_access(st: &CredStore) -> Result<Creds, CfError> { todo!() } // lock, re-read, refresh if <120s, save, unlock

// mcp.rs
pub struct McpClient { http: reqwest::Client, base: Url, sid: Option<String>, next_id: u64 }
pub struct ToolOut { pub is_error: bool, pub text: String }
impl McpClient {
    pub async fn connect(base: &Url, access: &SecretString) -> Result<Self, CfError> { todo!() }
    pub async fn call_tool(&mut self, name: &str, args: serde_json::Value) -> Result<ToolOut, CfError> { todo!() }
}

// js.rs
pub struct ApiReq { pub method: Method, pub path: String, pub query: BTreeMap<String, String>,
                    pub body: Option<serde_json::Value>, pub headers: BTreeMap<String, String> }
pub enum Program { Request, Mint, UserFile(String) }         // UserFile only from `cf exec`
pub fn render(p: &Program, args: &serde_json::Value) -> String { todo!() } // CONST text + `const args = <serde_json, U+2028/9 escaped>`

// api.rs: every verb goes through here
pub struct Api { mcp: McpClient, creds: Creds, scopes: ScopeIndex }
pub struct Plan { pub req: ApiReq, pub need: BTreeSet<Scope> }   // printed by --dry-run, never sent
impl Api {
    pub async fn open(st: &CredStore) -> Result<Self, CfError> { todo!() }
    pub async fn plan(&mut self, r: ApiReq) -> Result<Plan, CfError> { todo!() }       // resolve placeholders + pre-flight scope
    pub async fn send(&mut self, p: Plan) -> Result<serde_json::Value, CfError> { todo!() } // one 401 refresh+retry; refusal -> diagnose
    pub async fn search(&mut self, code: &str) -> Result<serde_json::Value, CfError> { todo!() }
    pub async fn docs(&mut self, q: &str) -> Result<String, CfError> { todo!() }
}

// scopes.rs
pub struct ScopeIndex { group_to_scope: BTreeMap<String, Scope> }
impl ScopeIndex {
    pub async fn load(api_search: impl AsyncFnMut(&str) -> Result<serde_json::Value, CfError>) -> Result<Self, CfError> { todo!() }
    pub async fn need_for(&self, m: &Method, path: &str) -> Result<Option<BTreeSet<Scope>>, CfError> { todo!() }
    pub fn diagnose(&self, refusal: &Refusal, granted: &BTreeSet<Scope>) -> CfError { todo!() }
}
pub struct Refusal { pub status: Option<u16>, pub ray: Option<String>, pub cf_errors: serde_json::Value, pub no_oauth_scope: bool, pub raw: String }

// mint.rs
pub struct MintPolicy { pub max_ttl: Duration, pub allow_account_wide: bool, pub deny_groups: Vec<String> }
pub struct MintReq { pub perms: Vec<String>, pub zone: Option<String>, pub ttl: Duration, pub task: String }
pub struct Minted { pub id: String, pub name: String, pub value: SecretString, pub expires_at: OffsetDateTime }
pub struct Minter<'a> { api: &'a mut Api, policy: &'a MintPolicy, st: &'a CredStore }
impl Minter<'_> {
    pub fn check(&self, r: &MintReq) -> Result<(), CfError> { todo!() }
    pub async fn exec_child(&mut self, r: MintReq, argv: &[OsString]) -> Result<std::process::ExitStatus, CfError> { todo!() } // mint, env-only, DELETE on exit
    pub async fn revoke(&mut self, id: Option<&str>) -> Result<usize, CfError> { todo!() } // None = all cf:<host>:*
    pub async fn sweep(&mut self) -> Result<usize, CfError> { todo!() }
}
```

## 4. Flows

- **Login (browser).** cf sends `User-Agent: cf/<ver> (+github.com/gui-wf/cfrs)` on every request [V: needed]. It runs discover, binds 127.0.0.1:0, then does DCR with that loopback redirect. A stored client is reused if the port can be rebound, otherwise cf registers again [U: whether CF matches the loopback port]. Then PKCE S256, `state`, and `resource=https://mcp.cloudflare.com/mcp` on both authorize and token. cf opens the browser, accepts one callback, checks state in constant time, and times out after 5 min. It exchanges the code, saves, and prints scopes, never tokens.
- **Headless.** cf prints the URL and races stdin against the listener. Paste a full URL or a bare code. Headless is chosen automatically under SSH with no display. Agent two-step: `--print-url` writes a 0600 pending file, and `--finish <url>` completes the login in a later turn.
- **Refresh.** `fresh_access` runs under flock and re-reads the file first, so concurrent processes trigger only one refresh. The rotated refresh token is saved before the unlock. A 401 from /mcp forces one refresh and one retry. `invalid_grant` gives `auth.expired` with hint `cf login`.
- **Request.** First, placeholders are resolved: `{zone:name}` becomes an id via one list call, and an ambiguous name is an error. Then the pre-flight check: if the needed scope is known and not granted, cf fails with `scope_missing` without calling the network. Unknown means it sends anyway. Next comes the execute call with the constant wrapper. The wrapper catches errors in JS and returns `{ok, r}` or `{ok:false, msg}`. Rust parses the status, ray and CF error JSON out of `msg`. The "No OAuth scope covers" sentence maps to `no_oauth_scope`, with hint `cf token exec --perm "<group>" ... -- <cmd>`. The server's refusal is the authority, and the diagnosis is advisory.
- **Scope add.** Authorize with `granted ∪ X`, after validating X against `scopes_supported` (an unknown scope gives a usage error naming the nearest matches). The session is replaced only after /token succeeds.
- **Mint (interop).** Needs `account-api-tokens.write`, which `cf login` grants only with `--allow-mint` (see 5). `MintPolicy.check` runs first. Mint and use then happen together. With `cf token exec`, the value comes back once over MCP into memory, goes only into the child env as `CLOUDFLARE_API_TOKEN`, and the token is DELETEd when the child exits. `expires_on` is a backstop. No value is ever written to disk, stdout or argv. The token name is `cf:<host>:<task>:<ts>`, so it is visible in the dashboard. An opportunistic hourly sweep deletes expired `cf:*` tokens. `cf logout` revokes them all.

## 5. Security model

| threat | mitigation |
|---|---|
| token in transcript or log | `SecretString`, redacted Debug, no token flag/env/print path at all; canary test greps every command's stdout/stderr/files |
| creds readable | 0700/0600 at create, refuse wider on load, atomic rename |
| code interception / CSRF | PKCE S256, state (constant time), 127.0.0.1 only, single use, 5 min |
| JS injection | `js.rs` is the only producer; constant programs; input only as a serde_json literal; property test through a real JS parser (boa) |
| **mint escalation**: `account-api-tokens.write` can mint beyond the OAuth scopes | never in default or hint-suggested scopes; `--add-scope account-api-tokens.write` refused without `--allow-mint`, whose prompt says "this lets cf create tokens with any permission you have"; `whoami` shows `escalation:true`; MintPolicy (deny token/membership/account-settings groups, zone required, ttl cap 1h default) is a client-side guard rail only, stated as such; tokens are short-lived, deleted on child exit, named, swept |
| agent prompt-injected destructive call | `--dry-run` on every mutating path; DELETE on non-tty requires `--yes`; scopes are opt-in per task |
| UA 403 | fixed UA constant; fake server 403s other UAs |

## 6. Test plan

The fake server lives in `tests/fake/` (axum, in-process, random ports). It serves discovery, `/register`, `/authorize` (approve, deny, or wrong state), `/token` (PKCE, `resource` required, rotation, `invalid_grant`, settable expiry) and `/mcp` (requires the session id, answers as SSE or JSON, 403s a bad UA). Its `execute` runs the generated JS in boa against a stub `cloudflare.request`. The stub sits on an in-memory REST fake: zones, dns_records CRUD, tokens POST/DELETE/list, and a per-operation scope table that throws the exact [V] error sentences.

- Login: browser, headless full URL, bare code, print-url/finish across processes, wrong state, timeout.
- Refresh: expiry, a two-process race that must produce exactly one /token call, a reused refresh leading to `auth.expired`.
- Scope: pre-flight miss (no network call), post-hoc 403 hint equals `cf login --add-scope dns.write`, add-scope then success, cancelled consent keeps the old creds.
- Mint: refused without `--allow-mint`, MintPolicy denials, token deleted after the child exits, value absent from every output and file.
- Injection property test, canary leak test, file-mode test, insta snapshots of every `--json` error (the agent contract).
- Live, `#[ignore]`, read-only: pin the refusal sentence the parser depends on, and diff the group-to-scope map against `scopes_supported`.
- Docs lint: no em dashes, no emojis.

## 7. Flake layout

```
flake.nix   crane; packages.default (cf, mainProgram, meta.license mit), apps.default,
            checks.{clippy,fmt,test,audit} (no network), devShells.default, overlays.default;
            completions + man via clap_complete/clap_mangen in postInstall
Cargo.toml  one crate. clap, tokio, reqwest(rustls), serde_json, url, sha2/base64/getrandom,
            secrecy/zeroize, fd-lock, tempfile, directories, open, thiserror, comfy-table, jaq-core, time
            dev: axum, boa_engine, insta, assert_cmd, proptest
```

Builds are capped at `-j4`.

## Synthesis decision

**Base: passthrough (A).** It is the only transport that the one-click credential reaches today [V]. A single door (`Api::plan`/`send`) means a contributor who copies the nearest verb gets auth, refresh, scope diagnosis, dry-run and injection safety for free. It also gives the deepest interface: the whole API from about 12 modules, with nothing to drift when Cloudflare adds endpoints. And it keeps the property that what the click allowed equals what a call can do, enforced by the server.

**Grafts:**
- From mint (C): `cf token exec`, kept as an explicit interop path rather than the core. Also from C: the MintPolicy guard rail, `cf:<host>:<task>` naming, sweep, revoke on logout, and the `{zone:name}`/`{account}` placeholders. Changed from C: the value is never cached on disk. It lives only in memory and the child env.
- From spec-typed (D): pre-flight scope check, `--dry-run`, `--yes` for a non-tty DELETE, `cf find`, ambiguous-name error, and the agent two-step `--print-url`/`--finish` (also in A).
- From A itself: the constant wrapper with JS-side catch, boa-backed fake execute, and the race-safe refresh.

**Rejected:**
- C as primary. The grant becomes maximal, so least privilege is client-side only. Every task also puts a REST bearer on disk and in flight, and C needs two transports.
- D's generated 3776-op command tree. There is no operationId [V], so names would come from heuristics plus an override table. Deep bodies end up as `--body @file` anyway. Binary size and staleness also count against it. Agents speak paths already.
- D's `--transport rest` with a stored token, for the same reason as C.
- C's fake that pattern-matches JS instead of running it. It tests a mock of the generator, not the generator.

**Unverified facts the design depends on, each with a fallback:**
- Group-to-scope mapping. If it fails, skip pre-flight and keep the server refusal as the authority.
- Loopback port matching. If it fails, run DCR on each login.
- Refusal sentence stability. A live pin test watches it, and a change degrades to `api.http`.
- execute size and time limits. If they bite, `cf token exec` covers big payloads.

## Open choices for Guilherme

1. **Minting in v1 or not.** `cf token exec` is the only way terraform or wrangler can get a DNS-write credential from one click. It also requires the escalation scope. The choice is between shipping it behind `--allow-mint` and leaving it out until Cloudflare caps minted policies to the OAuth grant.
2. **Default login scopes.** The read-only set above is one option. The other is the minimum (`offline_access user:read`), where each read is added on first refusal: more clicks, less standing access.
3. **The name `cf`.** It collides with other tools named cf (Cloud Foundry CLI, cloudflare's own experiments). Keep it, or ship as `cfrs` with a `cf` alias.
