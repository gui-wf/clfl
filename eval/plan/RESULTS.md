# Plan generation on the shared engine: probe results

Date: 2026-12-01. Engine: spirivia-gpud, granite-4.2-3b, 4096 context, no JSON-schema constraint. Read-only use (`status`, `generate`), under `agents-gpu.lock`. Raw data: `last-run.json`. Rerun: `eval/plan/probe.py`.

## Method

- Prompt of 643 tokens: a rules block plus a shortlist of 13 operations (METHOD path, one-line description, scope, read or WRITE, args). The shortlist is hand-picked and stands in for what stage 3 retrieval would hand the generative stage. The real repertoire (3776 ops behind `search`) does not fit 4096 tokens, so the whole-repertoire case is untested.
- Output: one JSON object `{steps:[{op,args,why}], scopes_needed, writes}`, temperature 0, max 400 tokens.
- 11 intents (EN and PT-PT, the 10 asked for plus a second PT read): DNS list, point www at a Pages site proxied, purge cache, list zones, show user, add TXT, delete record, permissions, list workers, one nonsense request.
- Validation offline: JSON parses, every op is in the list, required args present, no unknown args, `writes` equals "any step is a WRITE op". Correctness against hand-written expected op sequences and argument regexes (type, name, content, proxied, zone) in `probe.py`.
- First token latency is a separate call with `max_tokens=1` (prefill plus one token). The `generate` op does not stream.
- Caveat: the engine was busy (45 queued jobs, a diarization bench holding the GPU). The first request alone took 46 s to first token (cold or queued). Wall times are contended; the engine's own `cost.gpu_s` is shown in the notes below.

## Results

| # | intent | lang | first token s | total s | out tok | valid | correct | note |
|---|---|---|---|---|---|---|---|---|
| 1 | list the DNS records of skyisnt.blue | en | 46.1 | 36.98 | 90 | yes | yes |  |
| 2 | lista os registos DNS de abicoca.pt | pt | 3.02 | 31.88 | 77 | yes | yes |  |
| 3 | point www.skyisnt.blue at lifeq.pages.dev, proxied | en | 3.41 | 68.22 | 163 | yes | no | stopped at lookups, no POST, writes=false |
| 4 | limpa a cache de abicoca.pt | pt | 2.28 | 27.9 | 81 | yes | yes |  |
| 5 | list my zones | en | 3.39 | 48.91 | 65 | yes | yes |  |
| 6 | show my user | en | 4.37 | 31.92 | 67 | yes | yes |  |
| 7 | add a TXT record to skyisnt.blue named _verify with value hello123 | en | 4.2 | 75.0 | 173 | yes | no | right plan; strict check failed only on an extra GET /zones lookup step |
| 8 | apaga o registo A de old.skyisnt.blue | pt | 3.2 | 65.37 | 175 | yes | no | no DELETE step, writes=false |
| 9 | which permissions do I have? | en | 8.45 | 10.45 | 24 | yes | no | empty plan (refused a Cloudflare request) |
| 10 | lista os meus workers | pt | 5.33 | 15.52 | 24 | yes | no | empty plan (refused a Cloudflare request) |
| 11 | what is the best pasta recipe for four people? | en | 3.45 | 9.03 | 14 | yes | yes | correct empty plan |

Parsed 11/11, schema-valid 11/11, correct 6/11 strict (7/11 if an extra `GET /zones` lookup step is accepted, which is reasonable). Median first token 3.4 s (excluding the 46 s first call). Total 9 to 75 s, median 32 s, about 2 to 3 tokens per second under contention. Uncontended GPU cost per request was 4 to 15 s (`cost.gpu_s`), roughly 10 tokens per second.

## What it shows

- Format is not the problem: every output parsed and passed the schema, with no constraint, because the prompt is short and structured. No write was invented that the user did not ask for, and the nonsense request got the correct empty plan.
- Reads and simple writes are right (list DNS, list zones, user, purge, TXT). Compound requests are not: "point www at a Pages site" and "delete the A record" stopped after the lookup steps and never emitted the write, with `writes=false`. Two Cloudflare requests (permissions, workers) came back as empty plans, which is a wrong refusal.
- Both failure shapes are safe (Guard and consent still apply, nothing ran) but they are silent: the plan looks fine and is incomplete. clfl would need to detect "a write intent with no write step".
- Latency: even the best case (one-step read) took about 30 s wall and 8 s of GPU. clfl's design target is a visible answer in about 100 ms; this is a fallback, not a stage that can sit in the interactive path.

## Verdict

NOT VERIFIED as usable interactively. The engine route is no longer inconclusive on feasibility (it produces valid plans, unlike the CPU run's 1 token in 8 minutes), but on this probe it fails the two bars: correctness (6/11, with silent incompleteness on the writes that matter most) and speed (tens of seconds contended, seconds of pure GPU, for a 3B model on a 650-token prompt).

Open, not tested here: an uncontended run; prefix KV reuse (the shared prompt prefix would cut first-token time); the JSON-schema constraint when it ships; one retry with the Observation (design stage 5) on incomplete plans; a larger model; a two-step design where stage 4 `decide` picks ops and the model only fills arguments (the arguments in this run were right whenever the op was right).
