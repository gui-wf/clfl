# Deviations from design.md

Status: active
Created: 2026-12-02

The design (design.md, section 10) is the contract. Each place the built core differs from it is listed here with the reason. None of them changes a principle; the ones marked **open** are gaps, not choices.

## Shape

- **A one-package workspace, built with rustPlatform, not crane.** Decision 0011 says one crate with crane. The crate is one package that is its own workspace (`[workspace] members = ["."]`), so a second crate can join without a move. The flake uses nixpkgs' `rustPlatform.buildRustPackage` with an `outputHashes` pin for the gpud git dependency, fetched in the build sandbox, so no extra flake input is needed. Swap to crane if build caching of dependencies starts to matter.
- **The engine client is a pinned git dependency.** `spirivia-infer-client` comes from `github.com/gui-wf/gpud` at rev `c9583b5`, not a path into a working clone, because that clone is being cut over by another session. Bump the rev after the cut-over.
- **`Stage` is not a trait object.** design.md has `trait Stage` and `&[&dyn StageDyn]`. The stages are functions in `resolve.rs` called in cascade order, and the engine is the trait (`Engine`, implemented by `AnyEngine`). An async trait with `impl Future` returns is not object safe, and five fixed stages did not need dynamic dispatch. `resolve(cx, admit)` takes the engine through `Context`.
- **`Admission::decide(stage, plan)`** takes the winning stage and the bound plan, not `&[Evidence]` and the repertoire. Argument binding happens in `resolve`, so admission only needs to know which stage found the op and whether a model filled anything.
- **`ProgramTemplate.text` is a `String`**, not `&'static str`, because lenses are data files read at runtime (decision 0003), including user lenses in `$XDG_CONFIG_HOME/clfl/lenses/`.
- **`Fingerprint` is a hex string**, not `[u8; 32]`: it is written into plans and caches as JSON, and 16 hex digits of SHA-256 are enough to detect a change.
- **`Grant.expires_at` is Unix seconds**, not `OffsetDateTime`, so the `time` crate is not needed.
- **`Secret` instead of `secrecy::SecretString`.** A newtype with a redacted `Debug` and no `Display`, serialisable for the 0600 credentials file. Same guarantee, one dependency fewer.
- **`Provenance::Form { said, score }` was added.** A value read by form evidence ("skyisnt.blu" as skyisnt.blue) is neither typed nor from history; the plan records what was said and the score.
- **`guard::check` takes the lens's escalating scopes** as a fourth argument, because the Guard must refuse an escalating scope and the lens is the only place that knows them.
- **`runner::run` returns the plan with the observations**, so the caller can report and save the state the run reached.
- **The MCP client refreshes on a 401 itself** (once per request, under the credentials lock), instead of every caller handling `Unauthorized`.
- **`tests/fake/` in Rust (axum and boa) was not built.** The verify-clfl skill already has a fake OAuth and MCP server (`helpers/fake_server.py`) that covers plain-tools mode, refusal, rotation with grace, revocation, SSE, and repertoire mutation. The journeys (`tests/journeys.sh`) drive the real binary against it, in the flake check too. Code mode (boa running `execute`) is **open**: nothing drives the Cloudflare lens end to end yet.

## Behaviour

- **Form admission needs both measures.** Jaro-Winkler at or above 0.9315 *and* normalised Damerau-Levenshtein above 0.75 (eval/tolerance: 0.75 itself was noise). design.md calls Damerau-Levenshtein "the candidate second check"; it is used as a second check, not as an alternative.
- **A dry run sends nothing at all**, not even the read for the prior state. design.md 5 says `dry` runs the reads the plan needs; the verify-clfl harness proves a dry run by zero `tools/call` lines, and "dry means nothing reaches the server" is the stronger promise. The prior state is read when a write is proposed without `dry`, so a dry plan says "undo: not derived on a dry run".
- **Undo is derived by structure, for plain tools too.** A related read is a read op whose words are a strict subset of the write's words and whose required arguments the write has (`list_dns_records` for `update_dns_record`). Its rows are matched on `id` or `name`; the undo is the same write with the old values. No tool is named. When no row matches (a create), the plan says there is no undo; deriving a delete as the inverse of a create is **open**.
- **tools/list is read on every command that talks to the server**, not from a one-hour cache refreshed in the background (design.md 3.1). The session is open anyway, and the journeys show a rename must be seen on the very next command. The cache still exists, for the change report (`repertoire_changed`). The 100 ms first-line target is **not measured**: `reading:` prints after discovery.
- **Learned scope needs.** With no lens scope map, an op's need is unknown until the server refuses it. A `missingScope` refusal is stored per op id (`learned-*.json` in the cache) and used by the Guard next time, so a second run asks for consent before calling instead of after a refusal.
- **Replan after a refusal is not built.** `InvalidField`, `UnknownPath` and `Other` end the run with the server's words and the next command. Bounded replanning needs the decision and generative stages, which the engine does not offer yet (**open**).
- **Meaning and decision stages are wired, admission is not.** With the engine present, meaning (`embed_text`, spirivia's text embedder, which eval/tolerance did not measure) only builds the near list; `decide` and `entails` return `NoOp` because gpud has no such ops. No meaning result is ever admitted, matching eval/tolerance and eval/decide. With no engine, the near answer says "did not try meaning (no engine)".
- **Generative filling returns no probability.** gpud's `generate` gives text, no score, so `Provenance::Model.p` is 0.0 and the note says "unscored". The output is validated against the op's schema, and a plan with a model-filled argument is always shown, never auto-run.
- **History stores phrases and op ids only.** `clfl answer <q> <n>` choosing an op is an act and is stored as a correction, like `clfl no`.
- **The Cloudflare lens is unverified live.** Its catalog program and invoke template are written from the 1 Dec probe and the arena sketches, not run by clfl against mcp.cloudflare.com (no live `tools/call` from verification). Resolving a zone name to a `zone_id` path parameter is **open**.
- **The JS-parser property test is not built** (design.md 7, decision 0009). A unit test proves arguments enter as one JSON literal that round-trips and that U+2028 and U+2029 are escaped; parsing every rendered program with a real JS parser is **open**.
- **No JSON Schemas in `schema/`** for the agent contract (design.md 11.4). Replies are stable in shape and checked by the journeys; generating schemas from the types is **open**.
