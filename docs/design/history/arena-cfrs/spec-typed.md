# cfrs, shape D: spec-driven typed surface

Binary `cf`. The command tree is generated from the Cloudflare OpenAPI spec at build time, with a runtime
fallback (`cf api`) for anything the snapshot lacks. One `Transport` trait, two impls: MCP `execute`
(default, OAuth) and direct REST (an API token minted through MCP, opt-in).

Probe facts used here (1 Dec 2026, read-only `search`):
- The spec the MCP exposes has 2354 paths and 3776 operations.
- Operations carry `tags` (e.g. `["dns_records", "DNS Records for a Zone"]`) and `x-api-token-group`
  (`["DNS Write"]` for POST /zones/{zone_id}/dns_records).
- The probed op has NO `operationId` and no `security` field in the MCP copy. Command names are therefore
  derived from tag + method + path shape, not operationId. (Unverified: whether api-schemas upstream has
  operationIds; to check before committing to a naming scheme.)

## 1. Usage first

```
$ cf login --scope dns.write --scope zone.read
Open https://mcp.cloudflare.com/authorize?... (opened in browser)
Waiting on http://127.0.0.1:53817/callback ... ok
Logged in as gui@... account "Gui" (3f2a...). Scopes: dns.write zone.read offline_access. Expires in 60m (refreshes).

$ cf login --headless --scope d1.write
Open this URL in any browser:
  https://mcp.cloudflare.com/authorize?...
Paste the full redirect URL (http://127.0.0.1:53817/callback?code=...):
> http://127.0.0.1:53817/callback?code=abc&state=xyz
Logged in. Scopes added: d1.write.

$ cf zones list
NAME             ID                                STATUS
skyisnt.blue     8c1d...                           active
gui.wf           a07e...                           active

$ cf dns-records list --zone skyisnt.blue --type A
NAME                     TYPE  CONTENT        PROXIED  TTL   ID
lifeq-demo.skyisnt.blue  A     203.0.113.7    true     auto  91f0...

$ cf dns-records create --zone skyisnt.blue --type CNAME --name docs --content gui-wf.pages.dev --proxied
created 4be2... docs.skyisnt.blue CNAME gui-wf.pages.dev proxied

$ cf dns-records delete --zone skyisnt.blue --record docs.skyisnt.blue --dry-run
would DELETE /zones/8c1d.../dns_records/4be2...   (needs dns.write)

$ cf dns-records list --zone skyisnt.blue --json | jq -r '.[].name'
lifeq-demo.skyisnt.blue

$ cf d1 databases list --json            # agent path; stable JSON, envelope stripped
[{"uuid":"...","name":"lifeq","created_at":"..."}]

$ cf workers-scripts delete --script old-worker
error[scope_missing]: this needs scope workers-scripts.write (you have: dns.write zone.read d1.write)
hint: cf login --add-scope workers-scripts.write
(exit 4)

$ cf dns-records create --zone nope.example --type A --name x --content 1.2.3.4
error[not_found]: no zone named "nope.example" in account "Gui"
hint: cf zones list
(exit 3)

$ cf help dns-records create            # generated from spec: params, enums, required
$ cf find "purge cache"                 # local index over 3776 ops, then MCP docs
POST /zones/{zone_id}/purge_cache   cf cache purge --zone Z [--files ...] [--everything]
docs: https://developers.cloudflare.com/cache/how-to/purge-cache/

$ cf api GET /accounts/{account_id}/r2/buckets     # escape hatch, any path, placeholders filled
$ cf docs "d1 time travel"                          # MCP docs tool, plain text
$ cf auth status --json
{"account":"3f2a...","scopes":["dns.write","zone.read","d1.write","offline_access"],"expires_in":2817,"transport":"mcp"}
$ cf logout
```

Global flags: `--json`, `--account NAME|ID`, `--dry-run`, `--transport mcp|rest`, `--yes` (confirm deletes),
`-q`. stdout is data only; diagnostics on stderr; with `--json` errors are one JSON object on stderr.

## 2. Data model

```
~/.config/cf/config.toml          0600  default account, output, transport
~/.local/state/cf/session.json    0600  (or OS keyring via `keyring` crate when available)
```

```rust
pub struct Session {
    pub client_id: String,              // from DCR, reused across logins
    pub access_token: Secret<String>,
    pub refresh_token: Option<Secret<String>>,
    pub expires_at: OffsetDateTime,
    pub scopes: ScopeSet,               // granted, as returned by /token
    pub account: Option<AccountRef>,
    pub rest_token: Option<MintedToken>, // only for --transport rest
}
pub struct MintedToken { pub id: String, pub value: Secret<String>, pub expires_on: OffsetDateTime, pub groups: Vec<String> }
pub struct ScopeSet(BTreeSet<Scope>);
pub struct Scope(String);               // "dns.write"
pub struct AccountRef { pub id: String, pub name: String }

pub struct Config { pub account: Option<String>, pub output: Output, pub transport: TransportKind, pub user_agent: String }

pub struct CfError { pub code: ErrorCode, pub message: String, pub hint: Option<String>, pub http: Option<u16> }
#[repr(u8)] pub enum ErrorCode {
    Usage = 2, NotFound = 3, ScopeMissing = 4, AuthExpired = 5, Ambiguous = 6,
    Api = 7, Network = 8, Internal = 1,
}
impl CfError { pub fn exit_code(&self) -> i32 { todo!() } }
```

Generated, per operation (build.rs output, `include!`d):

```rust
pub struct OpSpec {
    pub group: &'static str,            // "dns-records" (from tag[0], kebab)
    pub verb: &'static str,             // list|get|create|update|replace|delete|<suffix>
    pub method: Method, pub path: &'static str,
    pub params: &'static [ParamSpec],   // path, query, body fields (flattened top-level only)
    pub token_groups: &'static [&'static str], // x-api-token-group
    pub scope: Option<&'static str>,    // via scope_map, see 4
    pub summary: &'static str,
}
pub struct ParamSpec { pub name: &'static str, pub loc: Loc, pub ty: ParamTy, pub required: bool, pub resolver: Option<Resolver> }
pub enum Resolver { Zone, Account, DnsRecord, Script, D1, Bucket /* ... */ }
```

## 3. Module map

```
src/main.rs        fn main() -> ExitCode
src/cli.rs         fn build_cli(ops: &'static [OpSpec]) -> clap::Command { todo!() }
                   fn dispatch(m: &ArgMatches, ctx: &mut Ctx) -> Result<Value, CfError> { todo!() }
src/ops.rs         include!(concat!(env!("OUT_DIR"), "/ops.rs"));   // static OPS: [OpSpec; N]
                   fn find(group:&str, verb:&str) -> Option<&'static OpSpec> { todo!() }
src/resolve.rs     async fn resolve(r: Resolver, input: &str, ctx: &Ctx) -> Result<String, CfError> { todo!() }
                   // id-looking input passes through; name -> list call -> exactly one or Ambiguous
src/transport.rs   #[async_trait] pub trait Transport {
                       async fn request(&self, req: ApiRequest) -> Result<ApiResponse, CfError>;
                       async fn search(&self, code: &str) -> Result<Value, CfError>;
                       async fn docs(&self, q: &str) -> Result<String, CfError>;
                   }
src/mcp.rs         struct McpTransport { http: reqwest::Client, session_id: Mutex<Option<String>>, auth: AuthHandle }
                   async fn initialize(&self) -> Result<(), CfError> { todo!() }
                   async fn tools_call(&self, tool:&str, args: Value) -> Result<Value, CfError> { todo!() }
                   fn render_execute(req: &ApiRequest) -> String { todo!() } // JSON-encoded req into a fixed JS template, no string splicing
src/rest.rs        struct RestTransport { http: reqwest::Client, token: Secret<String> }
src/auth/oauth.rs  async fn discover() -> Result<AsMetadata, CfError>; async fn register() -> Result<String, CfError>
                   async fn login(scopes:&ScopeSet, mode: LoginMode) -> Result<Session, CfError> { todo!() }
                   async fn refresh(s:&mut Session) -> Result<(), CfError> { todo!() }
src/auth/store.rs  fn load() -> Result<Option<Session>, CfError>; fn save(s:&Session) -> Result<(), CfError> // 0600, atomic rename
src/auth/mint.rs   async fn mint_rest_token(t:&McpTransport, groups:&[String], ttl: Duration) -> Result<MintedToken, CfError>
src/errors.rs      fn from_api(status:u16, body:&Value, op:&OpSpec, s:&Session) -> CfError { todo!() }
src/output.rs      fn render(v:&Value, op:&OpSpec, fmt: Output) -> String { todo!() } // table columns: name,type,content,id heuristics
build.rs           fn main() { /* read vendored openapi.json -> ops.rs, scope_map.rs */ }
```

## 4. Flows

Login: discover metadata, DCR once (client_id cached), PKCE S256 + state, loopback listener on 127.0.0.1
random port (RFC 8252), browser open; `--headless` prints URL and reads the pasted redirect URL, validates
`state`, exchanges code with `resource=https://mcp.cloudflare.com/mcp` (RFC 8707). Always `offline_access`.

Refresh: before every call if `expires_at - 60s < now`; on 401 refresh once and retry once. A refresh
failure becomes `AuthExpired` with hint `cf login`. File lock (`fd-lock`) around refresh+save so parallel
agent invocations do not race refresh-token rotation (unverified whether CF rotates refresh tokens).

Scope escalation: `cf login --add-scope X` re-runs authorize with `granted ∪ {X}`, replaces the session.
Missing scope is detected two ways: (a) pre-flight, the op's `scope` from `scope_map` is not in the
granted set, then fail fast without a network call; (b) post-hoc, a 403 from execute is mapped through the
same table. `scope_map` (token group "DNS Write" -> OAuth scope `dns.write`) is a hand-checked table
generated as a draft by build.rs by name normalisation; unmapped groups skip pre-flight. (Unverified: how
complete that name mapping is across ~400 scopes; needs a one-off audit.)

Headless agent: identical to login with `--headless`; `cf login --print-url` + `cf login --code <url>` as
two separate commands for agents that cannot hold a TTY.

REST transport (opt-in): `cf auth mint-rest --ttl 1h` uses execute to mint a token limited to the token
groups of the granted scopes, stores it in the session, deletes it on logout/expiry. Gains: speed, no
sandbox. Cost: a real API token on disk.

## 5. Security model

- Tokens are `secrecy::Secret`, never in Debug/Display, never in `--json`, never in `--dry-run` output.
- Store 0600, parent dir 0700, atomic write; refuse to read a group/world-readable store.
- Loopback bind 127.0.0.1 only, single use, state checked, 5 min timeout.
- Injection: execute receives code. Request data goes in as a JSON literal produced by serde, inside a
  constant template; no user string is ever concatenated into JS.
- Escalation: `account-api-tokens.write` lets a holder mint beyond OAuth scopes. `cf` never requests it
  implicitly; `mint-rest` asks for it explicitly and prints the escalation in the consent line.
- Threats: local malware reading the store (mitigated only by keyring); a malicious redirect paste (state
  check); a stale spec making a destructive call land on a different path (pinned spec hash, `--dry-run`);
  agent prompt injection driving deletes (`--yes` required for DELETE when stdin is not a TTY? decide: default
  require).
- User-Agent `cfrs/<ver>` always.

## 6. Test plan

- `fake-cf` test server (axum, in `tests/support`): `/.well-known/oauth-authorization-server`, `/register`,
  `/authorize` (auto-approve, returns code), `/token` (code + refresh grants, configurable expiry and scope
  grant), `/mcp` (initialize, session id, tools/list, tools/call for search/docs/execute where execute
  parses the fixed template's JSON payload instead of running JS), and `/client/v4/*` REST with token check.
- Golden tests: build.rs output on a trimmed spec fixture (names, collisions, params).
- CLI tests with `assert_cmd` + `insta`: each usage line in section 1 against fake-cf, including scope
  refusal, expiry-then-refresh, ambiguous name, headless paste, 0600 permissions.
- Property test: no token bytes ever appear in stdout/stderr across all commands (grep for the fake token).
- One manual live smoke (`cf zones list`, `cf dns-records list`) read-only, gated by env var.

## 7. Nix and crates

Flake: crane, `packages.default = cf`, `checks` = clippy, tests, golden; devShell with rust-analyzer.
The spec is vendored as `spec/openapi.json` with its hash; `nix run .#update-spec` refreshes it via `search`
(or api-schemas git) and regenerates. Crates: clap (builder, runtime tree), reqwest (rustls), tokio,
serde/serde_json, secrecy, oauth2 (PKCE) or hand-rolled, time, fd-lock, keyring (optional feature), comfy-table,
thiserror, async-trait; dev: axum, assert_cmd, insta, proptest.

## 8. Where this shape loses, and what flips it

- Generated naming: 3776 ops with no operationId in the copy probed means names come from tag+path heuristics;
  collisions and odd verbs (`dns-records scan-review`) need an override table. Sizable upkeep.
- Bodies: deep nested request schemas (rulesets, workers bindings) do not map to flags; falls back to
  `--body @file.json`, which is the passthrough shape anyway.
- Staleness: a build-time snapshot lags the live API; runtime discovery via `search` fixes it but loses static
  help/completions and adds a round trip.
- Binary size and build time grow with 3776 ops (estimate, unmeasured).
- An agent already speaks HTTP paths; for it, `cf api METHOD PATH` plus `cf find` may be all it needs, and
  the typed tree is mostly a human convenience.
- Flips toward passthrough (shape A/C): if names cannot be made stable, if scope_map cannot be derived, or if
  agents are the main users. Flips further toward D: if upstream api-schemas has stable operationIds and
  per-op OAuth scopes, then names and pre-flight scope checks become fully mechanical.
