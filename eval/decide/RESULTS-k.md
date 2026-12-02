# Decider over a wider LaBSE shortlist (k = 5, 10, 20): results

Date: 2026-12-02. Verdict: **widening does not pay for the decider.** Top 20 adds 3 right answers over top 5 (40 vs 37 of 94 answerable asks), but it loses 3 of 34 negatives to a wrong pick, and the decider's confidence saturates near 1.0 on wrong picks, so no usable auto-resolve threshold survives (zero-wrong threshold 0.894 at k=5, 0.9987 at k=10, 0.9983 at k=20). Top 10 is a wash. The shortlist-recall gain from eval/recall is real, but the decider cannot cash it. Keep k=5 for the decider; widening needs a better decider signal first (option descriptions, a calibrated threshold, or a different model). Rerun: `eval/decide/run.sh k` (about 25 minutes plus install and the 4.4 GB download). Raw rows: `eval/decide/scratch/decisions-k.jsonl` (ignored).

## Method

Same model, question, options-in-rank-order and scoring as `RESULTS.md` (Strands Decider 2B, CPU, 4 threads, torso bf16 because RAM was short at start). Per query, LaBSE top k plus `none of these`, k in 5, 10, 20. Queries: `eval/tolerance/queries.tsv` without typos (120) and `eval/recall/holdout.tsv` (28), 148 queries, 444 decisions. Right: pick is an accepted label. None: `none of these`. Wrong: any other pick (any pick at all for negative and near). Zero-wrong threshold: lowest pick confidence with no wrong auto-pick over the 148.

## Results (all 148 queries)

| Kind | n | k | Label in top k | Right | Said none | Wrong |
|---|---|---|---|---|---|---|
| synonym | 62 | 5 | 40 | 31 | 0 | 31 |
| synonym | 62 | 10 | 44 | 30 | 1 | 31 |
| synonym | 62 | 20 | 54 | 32 | 1 | 29 |
| analogy | 32 | 5 | 8 | 6 | 11 | 15 |
| analogy | 32 | 10 | 10 | 7 | 12 | 13 |
| analogy | 32 | 20 | 12 | 8 | 8 | 16 |
| negative | 34 | 5 | 0 | n/a | 30 | 4 |
| negative | 34 | 10 | 0 | n/a | 31 | 3 |
| negative | 34 | 20 | 0 | n/a | 27 | 7 |
| near | 20 | 5 | 0 | n/a | 9 | 11 |
| near | 20 | 10 | 0 | n/a | 7 | 13 |
| near | 20 | 20 | 0 | n/a | 5 | 15 |

Of the answerable asks where the label was in the list, the decider picked it for 37/48 at k=5, 37/54 at k=10, 40/66 at k=20: the hit rate falls as the list grows, so recall gains are mostly eaten.

## Per source (right / none / wrong, synonym + analogy; negatives none)

| Source | k | synonym right | analogy right | negative none | near none |
|---|---|---|---|---|---|
| tolerance (120) | 5 | 25/50 | 5/24 | 27/30 | 6/16 |
| tolerance | 10 | 24/50 | 5/24 | 28/30 | 5/16 |
| tolerance | 20 | 26/50 | 6/24 | 25/30 | 5/16 |
| holdout (28) | 5 | 6/12 | 1/8 | 3/4 | 3/4 |
| holdout | 10 | 6/12 | 2/8 | 3/4 | 2/4 |
| holdout | 20 | 6/12 | 2/8 | 2/4 | 0/4 |

The k=5 tolerance row reproduces RESULTS.md (25, 5, 27, 6). The holdout, written after the recall table was frozen, shows the same direction and the negative and near abstention collapsing at k=20.

## Confidence (all 148)

| k | Zero-wrong threshold | Auto-resolved right at it | Auto at 0.9 | wrong at 0.9 | Auto at 0.7 | wrong at 0.7 |
|---|---|---|---|---|---|---|
| 5 | 0.8940 | 7 (7 synonyms) | 7 | 0 | 26 | 9 |
| 10 | 0.9987 | 3 | 28 | 12 | 54 | 29 |
| 20 | 0.9983 | 4 | 32 | 15 | 54 | 28 |

At k=10 and 20 the decider is confidently wrong: 12 to 15 wrong picks at 0.9 or above, against 0 at k=5. The zero-wrong threshold only exists at a point where almost nothing resolves, and it sits within 0.0013 of 1.0, so it is not a usable gate. On the holdout alone, k=20 has 4 wrong of 5 auto-picks at 0.9.

## Latency per decision (median, mean, max; first call excluded)

| k | median | mean | max |
|---|---|---|---|
| 5 | 2.07 s | 2.21 s | 7.6 s |
| 10 | 2.53 s | 2.76 s | 7.7 s |
| 20 | 3.87 s | 3.96 s | 11.3 s |

The machine was quieter than in RESULTS.md (5.1 s median at load 60, bf16, 4 threads), so compare across k, not with that run. Cost grows about 1.9x from k=5 to 20.

## Meaning for the cascade

- The recommendation in eval/recall/RESULTS.md (widen to 10 or 20 for the decider) is not confirmed. The decider still says `none of these` on most negatives at k=10 (31/34) but not at k=20 (27/34), and its confidence stops separating right from wrong.
- The decider is the bottleneck, not recall. A more discriminating signal (option descriptions, summary and path) or a different decider is the next test, not a wider list. The stage-4 question for the user stays the safety net.
- Any wider list should be paired with a rule that treats confidence as unusable above k=5 here.

## Caveats

One run, one prompt, no option descriptions, options in rank order (position bias untested), bf16 torso, and the per-decision latency was measured on a machine whose load varied (RAM available rose from 7 to 25 GiB during the run). 148 queries, hand-written; the holdout is only 28.
