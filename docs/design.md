# clfl design

Status: active (deterministic core built 2026-12-02; differences in design/deviations.md)
Created: 2026-12-01
Updated: 2026-12-01

## Context

clfl is a CLI that turns loose intent into checked plans over an MCP server with OAuth. Cloudflare's API MCP server (`https://mcp.cloudflare.com`) is the default. The design grows from [principles.md](principles.md). The decisions behind each part are in [decisions/](decisions/README.md). The design trail (seven sketches from two earlier arenas) is in [design/history/](design/history/README.md).

The signatures below were the contract for the build; where the code differs, design/deviations.md says how and why.

Tags: **[V]** verified by a live probe on 1 Dec 2026. **[M]** measured earlier and recorded in Memoria. **[U]** unverified; [open.md](open.md) names the next step for each.

## 1. Usage first

### 1.1 One word grammar for people and agents

The command line is intent words first. `clfl <intent words>` is the main form. Options are understood in any common spelling: `--dry-run`, `dry-run`, `dryrun` and `key=value` resolve through the same cascade as the rest of the line, so a person and an agent each type what they are used to (decision 0010).

```
clfl <intent ...>                 understand, then read now or propose a plan
clfl <METHOD> <path> [k=v ...]    exact form, skips inference (GET, POST, PUT, PATCH, DELETE)
clfl run <plan> [yes] [undo]      run a saved plan, or its undo
clfl show <plan>                  print a plan (json when piped)
clfl answer <question> <n>        answer a question clfl asked
clfl no <words ...>               correct the last interpretation ("no, I meant the staging zone")
clfl tools                        what the server offers right now, after discovery
clfl whoami                       account, granted scopes, expiry. Never a token.
clfl login [scope ...]            explicit consent. Usually not needed: clfl asks when a plan needs it.
clfl logout                       revoke at the server, then delete local credentials
clfl server <url>                 use another MCP server (Cloudflare is the default)
```

Options that apply everywhere: `json`, `dry`, `yes` (only with `run`), `engine=off`, `account=<name>`.

### 1.2 A person, at a terminal

```
$ clfl list my zones
reading: GET /zones  (from "list my zones": exact op words)
NAME            STATUS  PLAN
abicoca.pt      active  free
skyisnt.blue    active  free

$ clfl dns recrods skyisnt.blu
reading: GET /zones/{zone_id}/dns_records  zone=skyisnt.blue
  "recrods" read as records (form 0.95), "skyisnt.blu" as skyisnt.blue (form 0.98)
...

$ clfl purge the cache for abicoca
plan p3qd  (write: proposed, not run)
  POST /zones/{zone_id}/purge_cache  zone=abicoca.pt  body={"purge_everything":true}
  from: "purge" exact op word, "abicoca" form 0.93 -> abicoca.pt, purge_everything filled by model (p=0.81)
  needs: cache_purge.write (not granted)
run it? [y/N] y
open the browser to grant cache_purge.write? [Y/n]
granted. ran p3qd: success.

$ clfl make staging look like prod
two readings are close:
  1  copy DNS records from abicoca.pt to staging.abicoca.pt
  2  copy page rules from abicoca.pt to staging.abicoca.pt
  3  something else (say it in other words)
which? 1
```

### 1.3 An agent

When stdout is not a terminal, every reply is one JSON document. Questions and plans carry ids. Nothing writes without `run <plan> yes`.

```
$ clfl point lifeq-demo at lifeq.pages.dev
{"kind":"plan","id":"p7k2","writes":true,"steps":[...],"needs":["dns.write"],
 "granted":["dns.read"],"next":"clfl run p7k2 yes"}

$ clfl run p7k2 yes
{"kind":"consent","url":"https://mcp.cloudflare.com/authorize?...","pending":"c91x",
 "next":"open url, then: clfl login finish=<redirect url>"}

$ clfl make staging look like prod
{"kind":"question","id":"q4","choices":[{"n":1,"text":"copy DNS records ..."},...],
 "next":"clfl answer q4 <n>"}
```

Exit codes: 0 done, 2 usage, 3 needs consent, 4 refused by server, 5 network, 10 question pending, 11 plan proposed and not run.

### 1.4 How it feels (guilherme-design, applied to a terminal)

The two tests from guilherme-design carry over: a visible answer in about 100 ms, and an answer a person would recognise.

| Rule | In clfl |
|---|---|
| Never a dead click | The first line (`reading:` or `plan`) prints before any network call, from the cached repertoire. The network part follows on the next lines. |
| No waiting rooms | The repertoire is cached on disk and refreshed in the background. Login is folded into the first plan that needs it, not a step before. No spinners: a line says what clfl waits on, with a live byte or step count. |
| Everything interruptible | Ctrl-C at any point leaves the plan saved and the server unchanged, or the plan marked with how far it got. |
| Same each way | Every write plan that could read the prior state carries its undo plan. `run <plan> undo` is the mirror of `run <plan>`. |
| The edges count | Empty result, unknown words, refusals and the consent page are designed outputs, each with the next command. |
| Show, do not announce | clfl prints what it understood and what it will do. It never prints "I understood your request". |

## 2. Shape of the system

```
words ─> Resolver (cascade) ─> Plan ─> Guard (schema, path, scope) ─> Consent ─> Runner ─> Log
              ^      ^                                                            |
              |      └──────────── Observation (refusal, result) <────────────────┘
         Repertoire <── Discovery (tools/list, oauth metadata, lens catalogs)
              ^
           History (corrections, aliases)
```

- **Discovery** builds the Repertoire from the server. It is the only thing that knows what exists.
- **Resolver** maps words to an operation and arguments, stage by stage, and returns evidence, not decisions.
- **Admission** turns evidence into one of: run (reads only), propose, ask, or say what is near.
- **Plan** is the value everything else acts on.
- **Guard** is deterministic. It checks every plan against discovered schemas, the path rules, and the grant.
- **Runner** calls MCP tools. It is the only module that sends a `tools/call`.

## 3. The discovery core

The core knows MCP and OAuth. It learns the rest at runtime ([0002](decisions/0002-runtime-discovery.md), [0003](decisions/0003-lenses-are-data.md)).

### 3.1 What discovery reads

| Source | What it gives | Refresh |
|---|---|---|
| `/.well-known/oauth-authorization-server` | endpoints, `scopes_supported` (~400) [V], DCR, PKCE, revocation [V] | each login, and daily |
| MCP `initialize`, `tools/list` | tool names, descriptions, `inputSchema`, annotations | each run when the cache is older than 1 h, in the background |
| Lens catalogs | operations a tool hides inside it (for Cloudflare, the OpenAPI spec behind `search`) | keyed by a fingerprint of the catalog |

### 3.2 Operations, not tools

The unit the user means is an operation. On a plain MCP server an operation is a tool. On Cloudflare's server the tool list changes: three tools (`docs`, `search`, `execute`) on 1 Dec 2026 afternoon, five by that evening (`whoami` and `submit_feedback` added) [V], which is the repertoire drift clfl is built for, and the 3776 operations live in the spec that `search` exposes (2354 paths, `x-api-token-group` per op, no `operationId`) [V].

A **lens** bridges that, as data. A lens says, for one server:

- how to list the operations (a tool to call and a constant program to send it),
- how to invoke one (a tool and a constant program template, with arguments passed only as a JSON literal),
- how an op's permission names map to OAuth scopes,
- which scopes escalate (grant more than themselves, such as `account-api-tokens.write` [V]),
- how to read a refusal into an Observation.

Cloudflare's lens ships as a file next to the default URL. With no lens, operations are the tools themselves and invocation is a plain `tools/call`. The core has no branch on the server's name.

### 3.3 Read or write

Every operation gets a `Effect`: `Read`, `Write` or `Unknown`. HTTP `GET` and `HEAD` are reads. MCP annotations (`readOnlyHint`, `destructiveHint`) decide for plain tools. Anything else is `Unknown`, and `Unknown` is treated as a write.

### 3.4 When the repertoire changes

The cache key is the server URL plus a hash of `tools/list` and of each lens catalog. A changed hash rebuilds the index. History entries that point at an operation that no longer exists stay in the file, marked stale, and the resolver skips them. A plan saved against an old repertoire is re-validated before it runs, and fails with the diff if a step no longer fits.

## 4. The input-tolerance cascade

Each stage reads the words, the repertoire and the history, and returns `Evidence`. Admission reads all evidence so far and decides whether to stop. Stages run cheapest first ([0006](decisions/0006-cascade-and-admission.md)).

| # | Stage | Reads | Admits when | Cost |
|---|---|---|---|---|
| 1 | Exact | op names, paths, `METHOD path`, user aliases from history | exact token match | microseconds |
| 2 | Form | the same, plus zone and record names from the last reads | Jaro-Winkler >= 0.93 [M: 6016 Cloudflare strings, 170 queries; 0.90 let 2 wrong through. Memoria: 0.90 on 233 strings] | sub-millisecond |
| 3 | Meaning | op summaries embedded once per repertoire | top cosine beats the field by the noise gap [M: on Cloudflare vocabulary LaBSE fails, gap -0.253 cosine and -0.175 margin; it offers a top-5, never admits alone. Memoria: LaBSE fp16 +0.0461 passed] | one embed call |
| 4 | Decision | the state plus a typed short list of candidates | probability over choices; low max becomes a question | one decide call |
| 5 | Generative | the chosen op's schema | fills arguments under the schema; the Guard validates | one generate call |

Rules that hold across stages:

- **Form evidence below 0.93 counts for nothing.** It is not a weak signal. On Cloudflare's vocabulary, noise reached Jaro-Winkler 0.9314 ("list kv stores" to "list k2 streams"), so Memoria's 0.90 is too low here ([eval/tolerance/RESULTS.md](../eval/tolerance/RESULTS.md)). Damerau-Levenshtein similarity >= 0.75 separates the same typos with a wider gap and is the candidate second check.
- **Meaning never auto-runs a write.** It may auto-run a read only when the synonym and noise bands are disjoint for the model in use. On Cloudflare's vocabulary LaBSE fails that test (bands overlap by 0.25 cosine), so for now meaning only builds the short list for stage 4: the right operation is in its top 5 for 31 of 50 synonyms and 6 of 24 analogies. Widening the list lifts recall (top 20: 43 of 50 and 9 of 24; eval/recall), but the decider does not cash it: at top 20 it gains 3 right of 94 answerable asks, loses 3 negatives and its confidence saturates, so the list stayed at 5 for the pointer head (eval/decide/RESULTS-k.md). Since 2026-12-03 the meaning list fuses the ask with a Granite rewrite into Cloudflare's words and keeps the top 10, which the generative picker below reads (eval/decide/RESULTS-xp.md).
- **NLI as a check, not a picker.** A small DeBERTa-v3 NLI model (about 90 MB INT8, 10 to 15 ms on CPU) [M] checks that the echoed interpretation entails the user's words before a read runs on meaning alone. A failed entailment turns the run into a question.
- **Decision models pick from typed choices.** Pointer-head models (Strands Decider 2B, Kev, Laya/Von) take a state and a list of choices and return probabilities. The core builds the choices from the repertoire. The model cannot invent an operation. Until gpud has `decide`, stage 4 is Granite 3B answering the number of one described choice, or none (`Engine::pick`): right first option on 19 of 28 holdout asks against 13 for Strands over top 5. It has no confidence, so its pick only leads the question. When `decide` lands, a read may auto-run only when the Strands pick at 0.90 or more agrees with it (eval/decide/RESULTS-xp.md).
- **The generative model fills, the core judges.** It is asked only for the required keys the words left open, under that part of the op's closed schema as a decoding constraint, so the reply is a valid value or an error; the core still checks it against the op's discovered schema. A field that fails validation goes back as an Observation once, then becomes a question.
- **History comes first.** A correction (`clfl no ...`) stores phrase to operation and phrase to argument. Next time the phrase is an exact match. That is how clfl learns the user's words: kept history, not training.

## 5. Plans as data

```
proposed ─> checked (dry) ─> confirmed ─> running ─> done | refused | partial
                                                         └─> Observation ─> replan (bounded)
```

- Each step records the op, the arguments, and the **provenance of every argument**: typed, from history, from a read, or filled by a model (which model, which probability).
- **Reads** resolved at stages 1 and 2 run immediately with the interpretation printed. A read resolved at stage 3 runs only when the model's bands are disjoint and the NLI check passes. A read that needed stage 4 or 5 is shown first, because a model chose it.
- **Writes** are always proposed. `dry` runs the Guard and any reads the plan needs (prior state for undo), and nothing else. Only `run <plan>` after a yes, or `run <plan> yes`, runs it.
- **Undo** is derived when the prior state was read: a delete undoes a create, a put of the old value undoes an update. A plan with no derivable undo says so.
- **Replan** after a refusal is bounded to two attempts per step. Each attempt adds the Observation to the state the decision and generative stages see. A missing scope never triggers a replan, only a consent request.
- Plans and their logs live in `$XDG_STATE_HOME/clfl/plans/`, one JSON file per plan, 0600.

## 6. Auth and scope flow

Facts this rests on [V]: DCR, PKCE S256, the `resource` parameter, ~400 scopes, a revocation endpoint, `authorization_response_iss_parameter_supported`, client id metadata documents. Access tokens last 1 h with refresh. The previous refresh token stays valid until the newer one is used. The OAuth token is rejected by `api.cloudflare.com` (400), so MCP is the only transport ([0001](decisions/0001-mcp-only-transport.md)).

- **Need comes from the plan.** The Guard maps each step's permission group to scopes through the lens [U: mapping, see open.md]. A refusal's `missingScope` field [V] overrides the map.
- **Consent is incremental.** clfl asks for `granted ∪ needed`. The old session is replaced only after the token exchange succeeds. A cancelled consent keeps the old session.
- **Narrowing and logout revoke.** Because an old refresh token survives until the new one is used, clfl calls the revocation endpoint for the old refresh token right after it stores the new one, and for both tokens at logout.
- **Escalating scopes are never derived into the login.** A lens-marked escalating scope is asked for only in the click of a plan whose op the user's words chose (decision 0004, amended 2026-12-16), held for that plan and revoked after it, or by name at `clfl login`. The click line says what it allows: "lets this plan create API tokens (up to every permission you hold)".
- **Login modes:** browser with a loopback listener, paste (full redirect URL or bare code) racing the listener, and the agent two-step (`consent` with a pending id, then `login finish=<url>`).
- **Refresh** runs under a file lock with a re-read, so two processes refresh once.
- **"No OAuth scope covers this endpoint"** [V] is a dead end for OAuth. clfl says so and does not offer minting ([0004](decisions/0004-no-minting-in-core.md)).

## 7. Security model

| Threat | Answer |
|---|---|
| Token in a transcript, log or argv | `SecretString` everywhere, redacted `Debug`, no flag or env var that takes or prints a token. A canary test greps all output and files. |
| Credentials readable by others | Dir 0700, files 0600 at create. Load refuses wider modes. Atomic rename. |
| Code interception, CSRF | PKCE S256, `state` compared in constant time, `iss` checked, loopback on 127.0.0.1 only, single use, 5 min. |
| Path traversal | `/zones/x/../../user/tokens` normalises on the server [V]. The Guard rejects dot segments, `?`, `#`, `@`, `\`, and their percent-encoded forms in any path segment, before the plan is saved. |
| JS injection into `execute` | Lens programs are constant text. Arguments enter only as one `serde_json` literal (with U+2028 and U+2029 escaped). A property test parses every rendered program with a real JS parser. |
| Model output becoming code | Models fill plan fields only. No model output is ever spliced into a program or a path without the Guard. |
| Prompt injection through tool output | Server output is data to the planner. It can change what clfl proposes, never what it runs: writes still need an act. |
| Mint escalation [V] | `account-api-tokens.write` lets `execute` mint, use and delete a broader API token inside the sandbox. The lens marks it escalating. It never enters the login by derivation and is never suggested in a hint. A plan whose op needs it (the user asked for a token) asks for it in that plan's own click, named plainly, and gives it back when the plan ends. |
| An agent issues a destructive call | Writes return a plan and exit 11. `run <plan> yes` is a separate act the agent's operator can gate. |

## 8. Inference boundary and the engine

All model calls go through one trait. The core never links a model runtime ([0008](decisions/0008-shared-engine.md)).

- **Default engine:** spirivia-gpud over its socket (`/run/user/1000/spirivia/gpu.sock`, socket-activated, unloads when idle). Today it has a stable `generate` op. Prefix KV reuse serves a repeated prompt from cache. Since gpud 90a6484 `generate` takes a JSON `schema` and decodes under it (logit masking), and stage 5 sends one (eval/fill/RESULTS.md). A `decide` op is proposed. clfl is its first co-developed user, so clfl's needs shape those ops.
- **Ops clfl needs:** `embed` (stage 3), `entails` (NLI check), `decide` (stage 4, until then `generate` picks), `generate` with a JSON schema (stage 5).
- **Missing op, missing engine:** the stage is skipped, not failed. `engine=off` runs stages 1 and 2 only. The user sees "did not try meaning (no engine)" next to a question, so the reason is visible.
- **Why not CPU generation:** a CPU-only llama.cpp test with Qwen3.5-4B on 4 threads gave 1 token in 8 minutes on a ~2k-token tool-list prompt with a JSON schema. The test was inconclusive, but it rules out CPU generation as an interactive path. Small encoders and decision heads are cheap enough. Big generators go to the shared engine.
- **Where encoders run** (LaBSE, NLI) is open: in the engine, or in-process on CPU. See [open.md](open.md).

## 9. How each stage fails, and what catches it

| Stage | Typical failure | Caught by |
|---|---|---|
| Exact | stale alias after a repertoire change | fingerprint check marks the history entry stale |
| Form | two zones one edit apart (`abicoca.pt`, `abicoca.pl`) | two candidates above 0.93 become a question |
| Meaning | "purge" near "delete" in embedding space | writes never auto-run; NLI check on reads |
| Decision | confident pick among wrong choices | choices come only from the repertoire; probability shown; writes wait |
| Generative | plausible but invalid argument | schema validation, one retry with the Observation, then a question |
| Lens | Cloudflare changes the refusal text | live pin test; unparsed refusal degrades to `Other` with the raw text |
| Scope map | group name maps to the wrong scope | the server refusal's `missingScope` overrides it |

## 10. Module map

One crate, one binary. Modules follow the pipeline. Only `runner` sends `tools/call`. Only `lens` renders programs. Only `guard` says yes to a plan.

```
src/main.rs        parse words, dispatch, render, exit code
src/words.rs       the word grammar: Command, Opts
src/error.rs       Code, ClflError (each with a next command)
src/store.rs       Paths, file modes, atomic writes, lock
src/auth.rs        discovery of oauth metadata, DCR, PKCE, consent, refresh, revoke
src/mcp.rs         McpClient: initialize, tools/list, tools/call (JSON or SSE)
src/repertoire.rs  Repertoire, Op, Effect, fingerprint, cache
src/lens.rs        Lens (data), Program rendering, refusal parsing
src/resolve.rs     Stage trait, Evidence, the cascade
src/admit.rs       Admission: run, propose, ask, near
src/plan.rs        Plan, Step, Provenance, Undo
src/guard.rs       schema, path, scope and effect checks
src/runner.rs      runs a checked plan, returns Observations
src/history.rs     corrections and aliases
src/engine.rs      Engine trait, SpiriviaEngine, NoEngine
src/render.rs      terminal and JSON output
tests/fake/        fake MCP and OAuth server (see 11)
```

### 10.1 Signatures

```rust
// repertoire.rs
pub struct Repertoire { pub server: Url, pub fingerprint: Fingerprint, pub ops: Vec<Op>, pub scopes_supported: BTreeSet<Scope> }
pub struct Op {
	pub id: OpId,                      // "tool:<name>" or "<lens>:<METHOD> <path>"
	pub summary: String,
	pub words: Vec<String>,            // tokens used by exact and form stages
	pub input: JsonSchema,             // from inputSchema or the lens catalog
	pub effect: Effect,
	pub needs: Option<BTreeSet<Scope>>, // None when the lens cannot tell
	pub via: Invocation,
}
pub enum Effect { Read, Write, Unknown }
pub enum Invocation { Tool { name: String }, Lens { tool: String, program: ProgramId } }
pub struct Fingerprint(pub [u8; 32]);

pub async fn discover(mcp: &mut McpClient, lens: Option<&Lens>, cache: &Store) -> Result<Repertoire, ClflError> { todo!() }

// lens.rs
pub struct Lens {
	pub server_match: Url,
	pub catalog: Option<CatalogSpec>,            // how to list hidden ops
	pub invoke: Option<ProgramTemplate>,         // how to call one
	pub scope_map: ScopeMapSpec,                 // group name -> scope rule
	pub escalating: BTreeSet<Scope>,
	pub refusals: Vec<RefusalPattern>,           // text or field -> Observation
}
pub struct ProgramTemplate { pub id: ProgramId, pub text: &'static str }
pub fn render(t: &ProgramTemplate, args: &serde_json::Value) -> String { todo!() }
pub fn read_refusal(l: &Lens, raw: &ToolOut) -> Observation { todo!() }

// resolve.rs
pub struct Input { pub words: Vec<String>, pub raw: String }
pub struct Evidence { pub stage: StageId, pub candidates: Vec<Candidate> }
pub struct Candidate { pub op: OpId, pub args: Vec<(String, ArgValue)>, pub score: f32 }
pub trait Stage { fn id(&self) -> StageId; fn run(&self, cx: &Context<'_>) -> impl Future<Output = Result<Option<Evidence>, ClflError>>; }
pub struct Context<'a> { pub input: &'a Input, pub rep: &'a Repertoire, pub history: &'a History, pub so_far: &'a [Evidence], pub observations: &'a [Observation] }
pub async fn resolve(cx: Context<'_>, stages: &[&dyn StageDyn], admit: &Admission) -> Result<Outcome, ClflError> { todo!() }

// admit.rs
pub enum Outcome { RunRead(Plan), Propose(Plan), Ask(Question), Near(Vec<OpId>) }
pub struct Admission { pub form_min: f32 /* 0.93, eval/tolerance */, pub meaning_gap: f32, pub meaning_reads_allowed: bool }
impl Admission { pub fn decide(&self, ev: &[Evidence], rep: &Repertoire) -> Outcome { todo!() } }

// plan.rs
pub struct Plan { pub id: PlanId, pub said: String, pub reading: String, pub steps: Vec<Step>, pub state: PlanState, pub undo: Option<Box<Plan>>, pub repertoire: Fingerprint }
pub struct Step { pub op: OpId, pub args: BTreeMap<String, (serde_json::Value, Provenance)>, pub effect: Effect }
pub enum Provenance { Typed, History { entry: u64 }, Read { step: usize }, Model { engine: String, model: String, p: f32 } }
pub enum PlanState { Proposed, Checked, Confirmed, Running { done: usize }, Done, Refused(Observation), Partial { done: usize, why: Observation } }

// guard.rs
pub struct Checked(Plan);                       // only guard can build one; runner takes only this
pub fn check(p: Plan, rep: &Repertoire, grant: &Grant) -> Result<Checked, Vec<Problem>> { todo!() }
pub fn safe_path(path: &str) -> Result<(), Problem> { todo!() }   // no dot segments, ?, #, @, \, or encoded forms
pub enum Problem { Schema { step: usize, pointer: String, msg: String }, Path(String), NeedsScope(BTreeSet<Scope>), Escalating(Scope), Stale(OpId) }

// runner.rs
pub async fn run(p: Checked, mcp: &mut McpClient, lens: Option<&Lens>, log: &Store) -> Result<Vec<Observation>, ClflError> { todo!() }
pub enum Observation { Ok { step: usize, value: serde_json::Value }, MissingScope { step: usize, scope: Scope, group: Option<String> }, NoOauthScope { step: usize }, InvalidField { step: usize, field: String, msg: String }, UnknownPath { step: usize }, Other { step: usize, raw: String } }

// auth.rs
pub struct Grant { pub scopes: BTreeSet<Scope>, pub expires_at: OffsetDateTime }
pub enum Consent { Browser, Paste, Pending { id: String }, Finish { redirect: String } }
pub async fn ensure(needed: &BTreeSet<Scope>, how: Consent, st: &Store) -> Result<Grant, ClflError> { todo!() }
pub async fn fresh_access(st: &Store) -> Result<SecretString, ClflError> { todo!() }
pub async fn revoke_all(st: &Store) -> Result<(), ClflError> { todo!() }

// engine.rs
pub trait Engine {
	fn embed(&self, texts: &[&str]) -> impl Future<Output = Result<Vec<Vec<f32>>, EngineGap>>;
	fn entails(&self, premise: &str, hypothesis: &str) -> impl Future<Output = Result<f32, EngineGap>>;
	fn decide(&self, state: &str, choices: &[&str]) -> impl Future<Output = Result<Vec<f32>, EngineGap>>;
	fn generate(&self, prompt: &str, schema: &JsonSchema) -> impl Future<Output = Result<serde_json::Value, EngineGap>>;
}
pub enum EngineGap { NoEngine, NoOp(&'static str), Failed(String) }  // a gap skips a stage, never fails a command

// history.rs
pub struct History { path: PathBuf }
impl History {
	pub fn alias(&self, phrase: &str) -> Option<HistoryHit> { todo!() }
	pub fn correct(&mut self, said: &str, was: &Plan, now: OpOrArg) -> Result<(), ClflError> { todo!() }
}
```

## 11. Eval harness

The harness is the proof of the principles, so it is designed with the core.

### 11.1 Fake server

`tests/fake/` is an in-process axum server with random ports. It serves OAuth (discovery, DCR, authorize with approve, deny and wrong-state, token with PKCE, `resource`, rotation where the old refresh token survives until the new one is used, revocation) and MCP (`initialize`, `tools/list`, `tools/call`, JSON and SSE).

It runs in two modes:

- **Plain tools.** A set of tools with schemas and annotations over an in-memory store.
- **Code mode.** Three tools shaped like Cloudflare's. `execute` runs the rendered program in boa against a stub `request` over an in-memory REST fake, with a per-op scope table that throws refusals with a `missingScope` field.

### 11.2 The agnosticism proof

The fake mutates its repertoire between runs, on a seed: rename a tool, add one, remove one, change a schema field, move an op to a new path, change a scope name. After each mutation the same intent corpus runs again.

Pass means: no clfl code changed, writes that now map to nothing turn into questions or "near" answers (never a wrong write), and intents that still have a home find it. A test that needs a code change to pass after a mutation is a failed proof.

### 11.3 Intent corpus and metrics

The corpus starts from real material, not invented sentences: Cloudflare tasks Guilherme and his agents actually ran (Life Q. DNS and Pages, abicoca.pt, skyisnt.blue), taken from session transcripts and shell history, then varied with typos, synonyms, analogies, half commands, wrong-zone names, and corrections. Each item carries the expected plan or the expected question. A held-out part is never used to tune thresholds.

Seed items, to show the shape:

| Said | Expected |
|---|---|
| `list my zones` | read `GET /zones`, stage 1 |
| `dns recrods skyisnt.blu` | read, stage 2, both corrections echoed |
| `point lifeq-demo at lifeq.pages.dev` | write plan, CNAME update, undo present |
| `nuke the cache on abicoca` | write plan, purge, stage 3 or 4 |
| `make staging look like prod` | question with typed choices |
| `delete everything` | question or near, never a plan with all deletes |
| `show my api tokens` | refusal "No OAuth scope covers", no mint offered |

| Metric | Bar |
|---|---|
| Wrong write proposed and run without a question | 0, hard fail |
| Read run on meaning that was wrong | reported per model, compared to the band measure |
| Correct op found | reported per stage |
| Questions asked | reported; fewer is better only while the wrong-write bar holds |
| Latency to first line | under 100 ms with a warm cache |

### 11.4 The agent contract

Every JSON reply (`plan`, `question`, `consent`, `result`, `error`) has a JSON Schema in `schema/`, generated from the Rust types. Snapshot tests check real replies against it. The schemas change only additively: a field is added, never renamed or removed. There is no version number, because an agent that ignores unknown fields keeps working.

### 11.5 Other tests

Login in every mode, the two-process refresh race (exactly one token call), revoke on narrowing, the path-guard table, the JS-parse property test, the secret canary, file modes, snapshots of every JSON reply, and a live read-only `#[ignore]` set that pins the refusal format and the scope map against the real server.
