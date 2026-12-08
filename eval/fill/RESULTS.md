# Stage 5 argument filling with the JSON-schema constraint: results

Date: 2026-12-05. Engine: spirivia-gpud at gpud main 90a6484 (PR #1, constrained decoding by logit masking), a private
instance on its own socket, Granite 4.2 3B, temperature 0, max 300 tokens, Radeon 860M. Rerun: `eval/fill/run.py [out.json]`
with `SPIRIVIA_GPU_SOCKET` (and `VARIANTS="free schema missing"`). Raw data: `run-2.json` (the run quoted below),
`run-1-contended.json` (first run, machine at load 30 to 50 with a second gpud on the GPU), `run-3-narrow.json`.

## Method

- 16 asks (EN and PT-PT) on 9 real Cloudflare operations: purge cache, create and list DNS records, delete a record,
  IP access rule, worker secrets, list workers, zone settings. Each op's input schema is built from Cloudflare's
  OpenAPI spec the way the lens catalog program and `ops_from_catalog` build it, then closed as `guard::close` does.
- The request is the one `Engine::generate` sends: same system prompt with the schema in it. Every call starts with a
  warm prefix cache (a `max_tokens: 1` call on the same prompt first; `cached_tokens` shows all but the last few
  prompt tokens served from cache).
- Variants:
  - `free`: the old path. No `schema`; the first JSON object is scraped from the text.
  - `schema`: `schema` is the whole closed op schema.
  - `missing`: prompt and `schema` hold only the required keys (here every path parameter), which is all
    `resolve` reads from the reply.
  - `narrow` (run 3): the prompt shows the whole schema, `schema` only the required keys.
- Scored: valid (the value fits the closed schema, missing required keys aside, as clfl checks it), each expected
  key, the required keys alone (what clfl uses), and invented values for keys the ask does not state (3 of them:
  a record id, two account ids). Latency is wall time per call and the engine's `cost.gpu_s`.

## Results (run 2, machine quiet)

| variant | valid | all keys right | required keys right | asks right on required keys | invented (of 3) | median wall s | p90 wall s | median out tok | median GPU s |
|---|---|---|---|---|---|---|---|---|---|
| free (old) | 15/16 | 24/37 | 13/19 | 9/16 | 3/3 | 5.49 | 10.84 | 53 | 4.06 |
| schema | 16/16 | 24/37 | 14/19 | 10/16 | 3/3 | 5.82 | 16.98 | 56 | 4.45 |
| missing (shipped) | 16/16 | 13/37 | 13/19 | 9/16 | 3/3 | 2.58 | 3.92 | 19 | 1.76 |
| narrow (run 3) | 13/16 | 11/37 | 11/19 | 7/16 | 3/3 | 2.29 | 21.83 | 28 | 2.06 |

The purge example ("purge everything in the cache of abicoca.pt", warm prefix): free 6.08 s wall (2.85 s GPU, 35
tokens), schema 4.85 s (2.52 s, 34 tokens), missing 2.69 s (1.27 s, 17 tokens). Run 1, under contention, had the
same validity and accuracy for free and schema (an `optional` variant without `required` was identical to
`schema`: the model never omits a key) and medians of 15 to 16 s wall.

## What it shows

- The constraint makes every reply a valid value (16/16). The one invalid free reply wrote `{"name": {"exact": "MX"}}`
  for a string field; constrained, the same ask came back valid. The constraint costs no measurable time per token.
- Time is output tokens. With the whole schema the model writes every optional field (`"comment": ""`, empty
  arrays, `false`), up to 292 tokens and 30 s for one DNS list. `resolve` reads none of them. Asking for the open
  keys only cuts the median from 56 to 19 tokens and 5.8 to 2.6 s wall (1.8 s GPU), p90 from 17 to 3.9 s.
- The price: 13 of 19 required keys right against 14 (the one difference is "cria um registo A em abicoca.pt para
  api com 192.0.2.10", where `missing` read the IP as the zone). The old path also scored 13.
- Showing the whole schema but constraining to the open keys (`narrow`) is worse on every count: three replies ran
  to 300 tokens without closing.
- No variant abstains. Asked for a record id or account id the ask does not contain, the model invents one
  ("A record", "unknown", "user_account_id") in 3 of 3. The constraint cannot help here: the key is required.
  This is why a model-filled plan is always proposed, never run (Admission), and why the value shows its source.
- Errors the model makes are reading errors, not format errors: the zone taken from the target
  (`lifeq.pages.dev`), the whole sentence as a zone, "worker api-gw" as a script name.

## Verdict

Shipped: `missing`. `Engine::generate` sends the closed op schema narrowed to the open required keys
(`engine::fill_schema`) as `schema`, requires `constrained: true` (the client refuses an unconstrained reply), and
parses the reply as the value itself; `first_object` is gone. Interactive in the sense of a few seconds (median
2.6 s, p90 3.9 s warm on a quiet machine), not the 100 ms target: stage 5 stays a fallback behind a shown plan.

Open: the invented values (try a check that the filled value, or a near form of it, occurs in the ask; "always use
https" to `always_use_https` shows it cannot be a verbatim match); more asks to separate 13 from 14 of 19.

Follow-up 2026-12-08: the invented values are closed in [RESULTS-ground.md](RESULTS-ground.md).
