# Open questions

Status: active
Created: 2026-12-01

Each question has one next drill: the smallest action that would answer it or move it. [U] facts in design.md point here.

| # | Question | Next drill |
|---|---|---|
| 1 | Does every `x-api-token-group` name map to a `scopes_supported` entry by a rule, and where does the rule break? | Run one read-only `search` that lists all group names, diff them against `scopes_supported`, and record the exceptions in the Cloudflare lens. |
| 2 | Does Cloudflare's DCR match loopback redirects by port, or by host only? | Register one client on port A, authorize with a redirect on port B, and record the answer. |
| 3 | How stable is the refusal format (`missingScope`, the "No OAuth scope covers" sentence)? | Write the live read-only pin test first, before any parser, and run it weekly. |
| 4 | What are `execute`'s limits on body size, CPU time and subrequests? | Send growing read-only payloads through `execute` until it refuses, and record each limit with the date. |
| 5 | Do the Memoria admission numbers (JW 0.90, LaBSE gap +0.0461) hold for Cloudflare operation summaries and zone names? | Answered 2026-12-01 in [eval/tolerance/RESULTS.md](../eval/tolerance/RESULTS.md): form needs JW 0.93; LaBSE bands overlap, so meaning does not auto-run. Zone and record names are still unmeasured: rerun with names from a real `GET /zones` read. |
| 6 | Where do encoders run: in spirivia-gpud, or in-process on CPU? | Time LaBSE and the NLI model on CPU on bubble-gum for one embed of 20 words; compare with a socket round trip to the engine. |
| 7 | What should spirivia's `decide` op take and return? | Write the request and response JSON for one clfl stage 4 call, and propose it on the spirivia `decide` thread. |
| 8 | Is a pointer-head decision model good enough to pick among 5 to 20 operation choices? | Answered 2026-12-02 in [eval/decide/RESULTS.md](../eval/decide/RESULTS.md) (Strands Decider 2B over LaBSE's top 5, CPU): top-1 25/50 synonyms and 5/24 analogies, 27/30 negatives answered none, but wrong picks at confidence 0.88 and 0.89, so only 0.90 or more auto-resolves (5 of 50 synonyms) and about 5 s per decision. Not a gate; it is the re-ranker before a question. Next: rerun with a wider shortlist and option descriptions (summary, path). |
| 9 | Is generative argument filling interactive on the shared engine with JSON-schema constraint? | When the schema-constraint PR lands, time one fill for the purge example with a warm prefix cache. |
| 10 | Should minting exist at all, as an explicit interop word for terraform and wrangler? | List the tasks Guilherme ran in the last month that needed a REST token, and count them. Zero means no. |
| 11 | How is a lens found for a server that is not Cloudflare? | Check whether MCP server metadata or the tool descriptions could point at a lens URL, by reading two other public MCP servers' `initialize` replies. |
| 12 | What goes into history, and is it private enough? | Decide which fields a correction stores (phrase, op id, argument names, not values) and write the schema. |
| 13 | How does clfl choose between several accounts? | Probe `GET /accounts` with a multi-account login and see whether the grant is per account. |
| 14 | How long is the repertoire cache good for, and what does a stale cache cost? | Fetch `tools/list` and the spec fingerprint daily for two weeks and log when they change. |
| 15 | How do reserved words and intent words collide in practice (`show me the zones`)? | Run the seed corpus through the word grammar and list every intent that starts with a reserved word. |
| 16 | What lifts meaning recall on Cloudflare's vocabulary? LaBSE puts the right op in the top 5 for 31 of 50 synonyms and 6 of 24 analogies. eval/recall (2026-12-02): rich option text, BM25 fusion, three small embedders and the mMARCO cross-encoder do not beat it; a synonym table lifts the main set to 45/15 but adds at most 1 of 20 on a holdout written after it; widening k does generalise (top 20: 43/9). Analogies stay at 2 or 3 of 8 on the holdout. | Done 2026-12-02 (eval/decide/RESULTS-k.md): the decider does not cash wider lists. Top 20 gives 40 vs 37 right of 94, loses 3 negatives (27/34 none, 31 at k=10), and confidence saturates (zero-wrong threshold 0.894 at k=5, 0.9987 at k=10). Next: option descriptions and path for the decider (#8), then Granite 3B query rewriting (eval/recall RESULTS, thread f) for analogies. |
| 17 | Should an op whose required path parameter cannot be filled from the words rank below one that needs none? Every agent's "list my zones" on the live server became a question (`GET /accounts/{account_id}/rules/lists` vs `GET /zones`), eval/agents/RESULTS.md. | Add the unfillable-parameter penalty to form ranking and rerun the T2 witness rows; the question should disappear without new ones in journeys.sh. |
| 18 | Can the "no zone named X; its zones: ..." refusal seed clfl's seen values, so the next typo'd call reads on form? | Parse the zone list out of the refusal (or read `GET /zones` once per catalog refresh) into `Seen`, then rerun T3: it should pass on the first clfl call. |
| 19 | Should keys a lens op does not declare go into `query` for a read (`dns records zone_id=x name=y`)? Opus T4 hit a question on `name=`. | Route undeclared keys of catalog reads into `query`, behind the schema check, and rerun T4. |
| 20 | Why does one extra word ("purge whole cache abicoca.pt") stop value filling? | Trace `resolve` on that phrase against the fake and find which stage drops `abicoca.pt` with "did not use". |
