# cfrs, shape C: token mint

One browser click gives cf an OAuth grant on mcp.cloudflare.com. cf does not use that grant for the work itself.
It uses it for three things only: minting short-lived, narrowly scoped ordinary API tokens (via MCP `execute`),
searching the OpenAPI spec (`search`), and reading docs (`docs`). Every actual change goes over plain REST
to api.cloudflare.com/client/v4 with a minted token. That token can also be handed to wrangler, terraform or curl.

Legend: [V] verified by probe on 1 Dec 2026, [S] from a primary source (read but not probed), [U] unverified, design assumption.

## 0. Why this shape is strongest

- **One transport for work, and it is the documented one.** REST v4 is the API that cloudflare-go, terraform,
  flarectl and wrangler speak. It has stable error codes, pagination and rate-limit headers. MCP `execute` is a
  JS sandbox with its own limits [U: CPU time, subrequest count, response size] and a tool result wrapped in text.
- **The OAuth grant is the only long-lived secret, and it never leaves the machine.** Minted tokens expire in
  minutes to hours and are tied to the resources of one task. A leaked task token is worth one zone for 1 h.
- **Interop for free.** `cf token exec -- terraform apply` puts CLOUDFLARE_API_TOKEN in the child env.
  No other shape can give wrangler a DNS-write credential with one click.
- **Server-side enforcement is finer than OAuth scopes.** A token policy names permission groups (436 exist [V])
  *and* resources (one zone, one account), and can add client IP ranges and not_before/expires_on [S].
  OAuth scopes are account-wide.
- **Auditable.** Each minted token has a name (`cf:<host>:<task>:<ts>`) visible in the dashboard and in
  `GET /accounts/{id}/tokens`, so a human can see and revoke what the agent holds.

## 1. Usage first

```
$ cf login
Open https://dash.cloudflare.com/oauth2/auth?... (also opened in your browser)
Waiting on http://127.0.0.1:53682/callback ... ok
Logged in as gui@example.pt, account "Guilherme" (3f1a...e2). Grant: minter (account-api-tokens.write, offline_access, zone.read, account.read)
```

```
$ cf login --headless
Open this URL in any browser, then paste the URL you land on (it will fail to load, that is fine):
https://mcp.cloudflare.com/authorize?response_type=code&client_id=...&code_challenge=...
redirect URL> http://127.0.0.1:53682/callback?code=...&state=...
Logged in as gui@example.pt.
```

```
$ cf dns list skyisnt.blue --json
{"ok":true,"data":[{"id":"9c..","type":"A","name":"lifeq-demo.skyisnt.blue","content":"...","proxied":true}],"token":{"id":"t_7f..","expires_in":3540,"policy":"dns:read@zone:skyisnt.blue"}}
```
(First call minted a 1 h token for `DNS Read` on that zone; later calls reuse it from the cache.)

```
$ cf dns set skyisnt.blue lifeq-demo CNAME lifeq.pages.dev --proxied
minted t_a1.. dns:write@zone:skyisnt.blue, expires 14:52 (1h)
updated CNAME lifeq-demo.skyisnt.blue -> lifeq.pages.dev (proxied)
```

```
$ cf api GET /zones/{zone:skyisnt.blue}/dns_records --query type=A
{"ok":true,"data":[...]}
$ cf api POST /accounts/{account}/d1/database --body '{"name":"x"}' --perm "D1 Write"
```
`{zone:name}` and `{account}` are resolved; `--perm` overrides the permission inferred from the path.

```
$ cf search "create a worker route"
POST /zones/{zone_id}/workers/routes   perm: Workers Routes Write   (zone)
GET  /zones/{zone_id}/workers/routes   perm: Workers Routes Read    (zone)
$ cf docs "d1 time travel restore"
```

```
$ cf token mint --perm "DNS Write" --zone skyisnt.blue --ttl 30m --name renew-cert
minted t_c3.. "cf:bubble-gum:renew-cert:20261201T1352" expires 14:22
(value kept in the cache; use `cf token exec` or `cf token env`)
$ cf token exec renew-cert -- terraform apply
$ cf token list
ID      NAME                POLICY                      EXPIRES  ORIGIN
t_7f..  cf:..:auto          dns:read@zone:skyisnt.blue  14:51    cache
t_c3..  cf:..:renew-cert    dns:write@zone:skyisnt.blue 14:22    cache
$ cf token revoke --all-mine
revoked 2 tokens
```

Agent error path (stderr, exit 3):
```
$ cf d1 list --json
{"ok":false,"error":{"code":"GRANT_MISSING","message":"minting needs permission group 'D1 Read', which the OAuth grant cannot mint","hint":"cf login --add d1.read","exit":3}}
```
Minting policy refused (exit 3):
```
{"ok":false,"error":{"code":"MINT_DENIED","message":"policy dns:write@account:* exceeds cf policy (max scope: one zone)","hint":"cf dns set <zone> ... or cf token mint --zone <zone>","exit":3}}
```
```
$ cf status --json
{"ok":true,"data":{"user":"gui@example.pt","grant":{"scopes":["account-api-tokens.write","offline_access","zone.read","account.read"],"access_expires_in":2210,"refresh":true},"tokens":2,"policy":"~/.config/cf/config.toml"}}
$ cf logout        # revokes all minted tokens, deletes the grant
```

## 2. Data model

Files (XDG, dir 0700, files 0600, written via tmp + fsync + rename, flock on `state.lock`):
- `~/.config/cf/config.toml`: non-secret: default account, mint policy (max ttl, allowed permission groups,
  require-zone-scope), output default.
- `~/.local/state/cf/grant.json`: OAuth client (DCR client_id), access_token, refresh_token, expires_at, scopes.
- `~/.local/state/cf/tokens.json`: minted token cache: id, name, value, policy, expires_at, created_by_task.
- Optional keyring backend (secret-service) for both, file fallback [design choice].

```rust
pub struct Grant {
    pub client_id: String,            // from DCR /register, reused across logins
    pub access: Secret<String>,       // OAuth, MCP only. Useless on REST [V]
    pub refresh: Option<Secret<String>>,
    pub expires_at: OffsetDateTime,
    pub scopes: BTreeSet<OAuthScope>, // e.g. "account-api-tokens.write"
    pub user: Option<String>,
    pub account_id: Option<AccountId>,
}
pub struct OAuthScope(pub String);

/// One permission group (name + id from /accounts/{id}/tokens/permission_groups [V], 436 of them).
pub struct PermGroup { pub id: String, pub name: String, pub level: Level }
pub enum Level { Account, Zone, User }       // from the group's "scopes" field [V]

pub enum Resource { Account(AccountId), Zone(ZoneId), AllZonesInAccount(AccountId) }
pub struct Policy { pub effect: Effect, pub groups: Vec<PermGroup>, pub resources: Vec<Resource> }
pub struct MintRequest { pub name: String, pub policies: Vec<Policy>, pub ttl: Duration, pub ip_in: Vec<IpNet> }

pub struct MintedToken {
    pub id: String, pub name: String,
    pub value: Secret<String>,         // never Display/Debug; zeroize on drop
    pub policies: Vec<Policy>, pub expires_at: OffsetDateTime,
}

pub struct MintPolicy {               // local guard rail, config.toml
    pub max_ttl: Duration,             // default 1h, hard cap 24h
    pub default_ttl: Duration,         // 1h
    pub allow_account_wide: bool,      // default false: zone-level groups must name a zone
    pub deny_groups: Vec<String>,      // default: "API Tokens Write", "Account Settings Write", "Memberships Write"
}

pub struct CfError { pub code: Code, pub message: String, pub hint: Option<String>, pub details: serde_json::Value }
pub enum Code {
    Usage,          // exit 2
    NotLoggedIn, GrantExpired, GrantMissing, MintDenied, PermMissing, // exit 3
    Api,            // exit 1, carries CF errors[] codes
    Network, Protocol, // exit 4
}
impl Code { pub fn exit(&self) -> i32 { todo!() } }
```

## 3. Module map

```
src/main.rs        clap derive, dispatch, render Result<Out, CfError>
src/cli.rs         Cli, Command enums
src/store.rs       Store { open, lock, load_grant, save_grant, load_tokens, save_tokens }
src/oauth.rs       discovery, DCR, PKCE, authorize URL, loopback + paste, code exchange, refresh
src/mcp.rs         McpClient: initialize, session id, tools/call, SSE or JSON body
src/mint.rs        Minter: build JS, call execute, cache, revoke, sweep
src/perms.rs       PermCatalog: group lookup, path -> group inference
src/rest.rs        RestClient: v4 calls with a minted token, pagination, error mapping
src/resolve.rs     {zone:name} / {account} placeholder resolution
src/cmd/{dns,zone,api,token,search,docs,login,status}.rs
src/out.rs         json envelope / human table
```

```rust
// oauth.rs
pub struct Pkce { pub verifier: Secret<String>, pub challenge: String }
pub async fn discover(http: &Http) -> Result<AuthServerMeta, CfError> { todo!() }
pub async fn register_client(http: &Http, meta: &AuthServerMeta, redirect: &Url) -> Result<String, CfError> { todo!() }
pub fn authorize_url(meta: &AuthServerMeta, client_id: &str, scopes: &BTreeSet<OAuthScope>, pkce: &Pkce, state: &str, redirect: &Url) -> Url { todo!() }
pub async fn wait_loopback(listener: TcpListener, state: &str) -> Result<String /*code*/, CfError> { todo!() }
pub fn parse_pasted(redirect_url: &str, state: &str) -> Result<String, CfError> { todo!() }
pub async fn exchange(http: &Http, meta: &AuthServerMeta, client_id: &str, code: &str, pkce: &Pkce, redirect: &Url) -> Result<Grant, CfError> { todo!() }
pub async fn refresh(http: &Http, store: &Store) -> Result<Grant, CfError> { todo!() } // under flock, re-read first

// mcp.rs
pub struct McpClient { http: Http, endpoint: Url, session: Option<String> }
impl McpClient {
    pub async fn connect(http: Http, grant: &Grant) -> Result<Self, CfError> { todo!() }
    pub async fn call(&mut self, tool: &str, args: serde_json::Value) -> Result<serde_json::Value, CfError> { todo!() }
}

// mint.rs
pub struct Minter<'a> { mcp: &'a mut McpClient, store: &'a Store, policy: &'a MintPolicy, catalog: &'a PermCatalog }
impl Minter<'_> {
    pub fn check(&self, req: &MintRequest) -> Result<(), CfError> { todo!() }           // local MintPolicy
    pub async fn get_or_mint(&mut self, req: MintRequest) -> Result<MintedToken, CfError> { todo!() } // cache hit if policy covers and >5 min left
    pub async fn mint(&mut self, req: MintRequest) -> Result<MintedToken, CfError> { todo!() }
    pub async fn revoke(&mut self, id: &str) -> Result<(), CfError> { todo!() }
    pub async fn sweep(&mut self) -> Result<usize, CfError> { todo!() }               // delete expired cf:* tokens server side
}
fn mint_js(account: &AccountId, req: &MintRequest) -> String { todo!() } // serde_json-encoded literal, no string interpolation of user input

// perms.rs
pub struct PermCatalog { groups: Vec<PermGroup>, fetched_at: OffsetDateTime }
impl PermCatalog {
    pub async fn load(store: &Store, mcp: &mut McpClient) -> Result<Self, CfError> { todo!() } // cached 24h
    pub fn by_name(&self, name: &str) -> Result<&PermGroup, CfError> { todo!() }
    pub fn infer(&self, method: &Method, path: &str) -> Result<Vec<&PermGroup>, CfError> { todo!() }
}

// rest.rs
pub struct RestClient { http: Http, base: Url }
impl RestClient {
    pub async fn request(&self, tok: &MintedToken, m: Method, path: &str, q: &[(String,String)], body: Option<serde_json::Value>) -> Result<serde_json::Value, CfError> { todo!() }
    pub async fn paginate(&self, tok: &MintedToken, path: &str, q: &[(String,String)]) -> Result<Vec<serde_json::Value>, CfError> { todo!() }
}
```

Path -> permission inference: the OpenAPI spec carries `x-api-token-group` per operation [U: field name and coverage
to confirm in cloudflare/api-schemas]. cf ships a build-time table generated from the spec (operationId, method, path
template, group names), refreshed by a flake app. When inference fails, `cf api` asks for `--perm` (exit 2, hint lists
candidates from `search`).

## 4. Flows

**Login.** discover -> DCR (once, client_id persisted) -> PKCE S256 + state -> authorize with
`resource=https://mcp.cloudflare.com/mcp` (RFC 8707) and the *minter grant*: `offline_access account-api-tokens.write
account.read zone.read user.read` -> loopback 127.0.0.1 random port (RFC 8252 sec 7.3) -> exchange -> save grant ->
MCP initialize, read `/user` and `/accounts` to fill user/account -> load PermCatalog.
Key point: the OAuth grant needs only the *mint* scope plus reads. Task scopes are expressed as token policies, not OAuth scopes.

**Refresh.** Before each MCP call: if access expires in < 120 s, flock, re-read, refresh if still stale, save rotated
refresh token atomically, unlock. invalid_grant -> delete grant, `GRANT_EXPIRED`, hint `cf login`.
Minted tokens are never refreshed: they are re-minted, which is cheap (one execute call).

**Headless.** `--headless` or no DISPLAY/BROWSER: print URL, read pasted redirect URL from stdin, check state, exchange.
Also race: listener still runs, so a browser on the same host wins without pasting.

**Per-command mint.** command -> required groups (typed verb tables, or inference) + resource (zone from the argument) ->
`get_or_mint` -> cache hit or mint via execute:
```js
async () => { const r = await cloudflare.request({method:"POST", path:"/accounts/<id>/tokens",
  body:{name, policies, expires_on, condition}}); return {id:r.result.id, value:r.result.value, expires_on:r.result.expires_on} }
```
The value travels back through the MCP response once, over TLS, into memory and the 0600 cache.
REST 403 with code 10000 (Authentication error) or 9109 [U: exact codes] -> `PERM_MISSING` naming the group, hint
`cf api ... --perm "<group>"`.

**Scope escalation (adding a scope later).** Two layers:
1. Token layer: new task needs `Workers Scripts Write` -> just mint another token. No click. This is the common case.
2. Grant layer: if the minter grant itself refuses (e.g. Cloudflare limits minted policies to the OAuth scopes [U],
   or a new read scope is needed for MCP), `cf login --add d1.write` re-runs authorize with union(old, new) scopes,
   same client_id; on success, replace grant atomically; the old refresh token is discarded.

**Revocation and rotation.** `cf token revoke <id>|--all-mine`, `cf logout` (revoke all `cf:<host>:*`, then drop grant).
`cf token sweep` runs opportunistically (at most once per hour, on any command) to delete expired cf-named tokens,
so the dashboard does not fill up [U: whether CF auto-deletes expired tokens; probe showed listing only].

## 5. Security model and threats

| Threat | Mitigation |
|---|---|
| Token printed in transcript (agent context) | `Secret<T>` without Display; `token env/print` require a TTY and `--reveal`; `token exec` sets env for child only; tokens never in argv or logs |
| Stolen minted token | short TTL (default 1h), one zone, optional `request.ip.in` [S] of current egress, revoke on logout |
| Stolen grant file | 0600, optional keyring; refresh rotation [U whether CF rotates]; `cf logout` revokes server side [U revocation endpoint] |
| **Escalation: account-api-tokens.write can mint beyond OAuth scopes** [V caveat] | This is the central weakness. Local `MintPolicy` deny list (no token-admin, membership, account-settings groups), zone-required by default, TTL cap. Honest: this is a client-side guard; any process holding the grant can bypass cf. Effective privilege of a cf login = everything the user can do. Server-side the only ceilings are the user's role and token policies. |
| JS injection into execute code | requests encoded via serde_json into a JSON literal, parsed in JS with `JSON.parse`; no string concatenation of user input |
| Code-mode server sees token values | it is Cloudflare's own server, same trust root as the API; alternative: mint with `fetch` inside sandbox to keep value inside [V that pattern works] but then cf cannot use REST, which defeats this shape |
| Auth code interception | PKCE S256, state, loopback on 127.0.0.1 only, exact-match redirect |
| UA blocks | always send `User-Agent: cfrs/<ver>` [V needed] |

## 6. Test plan

- **Fake server** (`tests/fake/`, axum, in-process on random port): `/.well-known/oauth-authorization-server`, `/register`,
  `/authorize` (auto-approve, returns redirect), `/token` (code + refresh, rotation, invalid_grant switch), `/mcp`
  (initialize, session header, tools/list, tools/call for `search`/`docs` canned, and `execute` interpreted by a tiny
  pattern matcher over the generated JS: recognize the mint and delete templates by parsing the embedded JSON literal,
  not by running JS), and `/client/v4` REST (tokens table, zones, dns_records with policy enforcement: 403 if the
  token's policy lacks the group or zone). Responses in both JSON and SSE.
- Unit: PKCE vector (RFC 7636 appendix B), pasted URL parse, mint_js encoding round trip with hostile names,
  MintPolicy cases, path inference table, error -> exit code map, Secret never in Debug output (proptest on all errors).
- Integration against fake: login loopback, login headless with piped paste, refresh race (two processes, one refresh),
  cache reuse vs re-mint near expiry, 403 -> PERM_MISSING hint, logout revokes all.
- Live smoke (opt-in, `CF_LIVE=1`, manual): login, mint DNS Read 5 min, list, revoke, assert token gone. Read-only otherwise.
- Snapshot tests (insta) for `--json` envelopes; these are the agent contract.

## 7. Nix flake and crates

```
flake.nix        crane: packages.default (cf), checks.{clippy,fmt,test,audit}, devShells.default, apps.gen-perms
crates: single crate, src/ as above; build.rs not needed (perms table checked in, regenerated by apps.gen-perms)
```
Crates: clap (derive), tokio (rt, net, macros), reqwest (rustls, json, stream; no openssl), serde/serde_json,
toml, url, oauth2 [or hand-rolled: 150 lines; prefer hand-rolled for DCR + resource param control], sha2 + base64 + rand
(PKCE), secrecy + zeroize, time, fs4 (flock), directories, keyring (optional feature), thiserror, eventsource-stream (SSE),
open (browser), ipnet. Tests: axum, insta, tempfile, assert_cmd.

## 8. Where this shape loses, and what flips it

- **The grant is maximal anyway.** Because account-api-tokens.write can mint anything [V caveat], the "exact scopes a task
  needs" promise lives in cf's config, not on Cloudflare's side. Shape A (MCP passthrough with fine OAuth scopes) gets
  real server-enforced least privilege for the session. If the requirement "one click grants exactly the scopes" is read
  strictly, C fails it. Flips to C if Cloudflare caps minted policies to the grant's OAuth scopes [U, probe-able with a
  throwaway mint, not allowed here].
- **Secrets on disk and in flight.** Every task token passes through the MCP response and into a cache. Shape A never holds
  a REST-capable bearer at all.
- **Token sprawl and the account limit.** Each mint is a dashboard object; there is a per-account token cap [U, ~50?].
  Sweep must work or cf breaks the account's token list.
- **Mint scope may be unavailable** on some accounts/roles (non-Super-Admin members) [U]; then C has no fallback except A.
- **Two transports to test and maintain** (MCP + REST) versus one.
- **Permission inference** depends on spec metadata quality [U]; A does not need it (the MCP scope check already names the
  missing scope on refusal).
- **Facts that flip toward C:** need to hand credentials to wrangler/terraform; MCP execute limits (timeouts, response
  size, no streaming) bite on big lists or uploads (Workers scripts, R2); Cloudflare deprecates or rate-limits code-mode
  execute; per-task audit trail is valued.
- **Facts that flip away:** OAuth access token accepted on REST directly (then neither mint nor MCP is needed for work);
  Cloudflare restricting `account-api-tokens.write` from OAuth clients; execute gaining a stable typed `request` tool.

Recommended hybrid if C wins the arena: default to MCP passthrough for ordinary verbs, and make `cf token mint/exec`
the explicit interop and big-payload path, with the local MintPolicy and TTL cap. That keeps C's best argument and
drops most of its standing risk.
