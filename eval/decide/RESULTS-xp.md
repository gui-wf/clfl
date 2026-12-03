# Cashing the missed recall: descriptions, query rewriting, and Granite as the picker

Date: 2026-12-03. Verdict: **Granite 3B (through spirivia-gpud) picking a number from the described top 10 of the ask fused with its own rewrite** puts the right first option on 19 of 28 holdout asks against 13 for the Strands Decider over LaBSE's top 5, and on 77 of 120 main-set asks against 63. Auto-resolution is unchanged, because the pick only orders the question. Shipped in clfl as stage 4 (`Engine::pick`, `Engine::rewrite`, `resolve::fuse`). Rerun: `eval/decide/run.sh xp rewrite`, `xp rewrite 2`, `xp`, `xp gpick 10 union`, `xp report` (hold `/run/user/1000/agents-gpu.lock`; about 70 minutes CPU for the Strands variants, 5 minutes GPU for Granite). Raw rows: `eval/decide/scratch/decisions-xp.jsonl` (ignored).

## Method

Queries, labels and scoring as `RESULTS-k.md`: `eval/tolerance/queries.tsv` without typos (main, 120) and `eval/recall/holdout.tsv` (28). Pool: the same 6016 vocabulary strings. LaBSE ranks them.

- **End-to-end (e2e)**: right first option on synonym and analogy asks, plus `none` on negative and near-but-wrong asks. Out of 28 (holdout) and 120 (main).
- **Auto**: picks that would run without a question. For Strands variants: pick confidence at 0.90 or more (`admit::DECIDE_READ_MIN`). A wrong auto-pick is the safety failure. No write op is in reach of either rule. clfl's admission never runs a meaning-resolved write, and this work does not change admission.
- **Rewrite**: Granite 4.2 3B on spirivia-gpud (Vulkan), temperature 0, 3 few-shot examples written to avoid every eval label: "map the request to the Cloudflare operation it most likely means, verb + Cloudflare noun". Prompt 1 also allowed `none`. It said `none` for 108 of 148 asks, including 59 of 94 answerable ones, so prompt 2 (always rewrite) feeds every shortlist. Median 0.44 s per rewrite.
- **Descriptions**: per option, a line from the spec (`operation: GET /zones/{zone_id}/dns_records (DNS Records)`, `product area with 12 operations`, `URL path part, as in ...`, `API token permission ...`).
- **Union**: reciprocal-rank fusion (k 60) of LaBSE rankings for the ask and its rewrite.
- **Granite pick (gp)**: the same Granite, given the numbered, described shortlist plus `0. none of these`, answers a number. There is no confidence, so it never auto-resolves.

## Results

| Variant | Shortlist | Holdout e2e /28 | syn /12 | ana /8 | neg /4 | near /4 | Main e2e /120 | Auto right/wrong (holdout, main) | Max wrong conf | Median s |
|---|---|---|---|---|---|---|---|---|---|---|
| base5 (baseline, Strands) | ask top 5 | 13 | 6 | 1 | 3 | 3 | 63 | 2/0, 5/0 | 0.893 | 1.9 |
| desc5 | ask top 5, described | 13 | 5 | 0 | 4 | 4 | 62 | 0/0, 0/0 | 0.648 | 3.2 |
| desc10 | ask top 10, described | 14 | 6 | 0 | 4 | 4 | 61 | 0/0, 2/0 | 0.790 | 6.1 |
| rw5 | rewrite top 5 | 14 | 7 | 2 | 4 | 1 | 70 | 1/0, 6/**1** | 0.905 | 1.9 |
| rwdesc5 | rewrite top 5, described | 17 | 8 | 1 | 4 | 4 | 64 | 0/0, 0/0 | 0.523 | 8.2 |
| union | fused top 5 | 12 | 7 | 2 | 3 | 0 | 67 | 1/0, 7/**1** | 0.913 | 2.1 |
| uniondesc | fused top 5, described | 16 | 8 | 0 | 4 | 4 | 67 | 0/0, 0/0 | 0.648 | 4.1 |
| rwstate5 | ask top 5, rewrite in the state | 16 | 8 | 1 | 4 | 3 | 72 | 1/0, 7/**1** | 0.905 | 2.0 |
| unionstate | fused top 5, rewrite in the state | 15 | 8 | 2 | 3 | 2 | 70 | 2/0, 9/**1** | 0.926 | 1.8 |
| desc5 + rewrite-says-none gate | | 9 | 1 | 0 | 4 | 4 | 57 | 0/0, 0/0 | | |
| **gp10 (Granite picks)** | **fused top 10, described** | **19** | 9 | 2 | 4 | 4 | **77** | n/a | n/a | 2.2 + 0.4 |
| gp20 (Granite picks) | fused top 20, described | 19 | 9 | 2 | 4 | 4 | 76 | n/a | n/a | 2.5 + 0.4 |
| gp5rw (Granite picks) | rewrite top 5, described | 18 | 10 | 2 | 4 | 2 | 74 | n/a | n/a | 1.4 + 0.4 |
| **gp10 pick, auto = base5 at 0.90 agreeing** | | **19** | | | | | **77** | **2/0, 5/0** | | |

Main-set details for gp10: synonyms 32/50 (base 25), analogies 5/24 (5), negatives 29/30 (27), near 11/16 (6).

Shortlist recall@5 (synonym/analogy) with LaBSE: ask 31/6 main, 9/2 holdout; rewrite 32/8, 10/3; fused 32/7, 10/3. At 10: ask 34/7, 10/3; fused 38/8, 10/4.

## Threads

- **Option descriptions for the Strands Decider (open #8). CLOSED: they do not raise top-1, but they calibrate.** With descriptions, top-1 synonyms drop (main 25 to 17). Negatives and near-misses become almost all `none` (34/34 and 18/20), and wrong-pick confidence falls to 0.65 or below. As a result nothing reaches 0.90, so the auto lane closes. They also make every call 1.5 to 4 times slower (the descriptions lengthen the prompt).
- **Granite 3B query rewriting (eval/recall thread f). PARTLY: a small recall gain, a large gain once Granite also picks.** The rewrite lifts holdout recall@5 from 9/2 to 10/3 and main analogies from 6 to 8. Fed to the Strands Decider (rw5, union, rwstate5, unionstate), e2e rises (main up to 72), but each of these variants puts one wrong pick at 0.905 to 0.926, above the 0.90 gate. Without the stricter rule below, they are unsafe.
- **The rewrite's own `none` as an abstain gate. CLOSED: it hurts.** It abstains on 59 of 94 answerable asks.
- **Granite as the picker. WINNER.** The rewriter and picker together beat the 2B pointer head by 6 asks on the holdout and 14 on the main set. They also abstain on every holdout negative and near-miss, and on 29/30 main negatives. Neither is calibrated, so neither may resolve on its own.
- **A wider list for Granite (gp20). CLOSED: k = 10 stays.** Top 20 holds the label for 54 main asks against 46, but Granite's e2e ties on the holdout (19) and drops one on main (76). Granite, like the pointer head, does not cash recall beyond 10.
- **Keeping auto-resolution safe.** The rule "pick from gp10, auto-run only when the plain Strands top-5 pick is at 0.90 or more and names the same option" reproduces the baseline auto lane exactly (2 right and 0 wrong on the holdout, 5 and 0 on main). It adds no wrong picks and keeps the gp10 e2e. If the agreeing decider is rwstate5 instead, it takes 7 main auto-picks with 1 wrong at 0.90, and 0 wrong at 0.92. That is a possible later gain, but with no margin.

## What shipped in clfl

- `resolve::meaning` ranks the ask and its Granite rewrite (`Engine::rewrite`) by the engine's embedder and fuses them (`resolve::fuse`), keeping the top 10.
- Stage 4 calls `Engine::pick` with (name, summary) choices. Granite's pick leads the `near` question, and its `none` becomes a note. Nothing is admitted from it; admission is unchanged.
- `Engine::decide` (Strands) stays declared for the agreement rule above, waiting on gpud's `decide` op (open question 7).

## Caveats

- clfl embeds with gpud's `embed_text` (granite-embedding-107m), not LaBSE. `run.sh xp gembed` measures the fusion with that embedder too. Recall (synonym/analogy) for the ask alone vs fused with the rewrite: holdout @5 9/2 to 10/3, @10 10/3 to 10/3; main @5 28/4 to 28/9, @10 32/8 to 33/9. The gain holds, and is larger on analogies. The picks were measured over LaBSE shortlists.
- The holdout has 28 asks, so one ask is 3.6 points. The direction (+6 holdout, +14 main, with both splits moving the same way) is consistent, but the size is not precise.
- Granite runs on the GPU and competes with the desktop's time budget. gpud answered `busy` during the rewrite pass, and the client retries as told.
- One author wrote the queries, labels and few-shot examples. The examples were checked against every label.
