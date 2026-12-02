# Decision model over LaBSE's shortlist: results

Date: 2026-12-02. Verdict: **NOT VERIFIED** as a gate that resolves meaning on its own. It improves top-1 a lot and abstains on most negatives, but its confidence is not calibrated enough to auto-run without a question, and it is slow on this CPU. Rerun: `eval/decide/run.sh` (about 15 to 25 minutes). Raw rows: `eval/decide/scratch/decisions.jsonl` (ignored).

## Model choice

Strands Decider 2B (`StrandsAgents/strands-decider-2B-hobson-v19`, pip `strands-decider` 0.4.0): Apache-2.0, a LoRA adapter plus pointer head on Qwen3.5-2B-Base, 4.4 GB of weights on disk (under the 6 GB cap). It is the first choice in the brief and typed `choice` questions are what it was built for: one forward pass per decision, a probability per option, a temperature fitted for the choice kind. Kev 0.8B and Laya/Von were not needed, so they were not run. Loaded on CPU, 4 threads, torso in bf16: the library upcasts to fp32 (about 9 GB) but only 5 to 12 GB were free on a machine at load average 60, so `run.py` keeps bf16 when MemAvailable is under 14 GiB (slower per the library's own note).

## Method

- Reused `eval/tolerance/queries.tsv` (170 queries: 50 typo, 50 synonym, 24 analogy, 30 negative, 16 near) and the vocabulary and LaBSE embedder of `eval/tolerance/run.py` (6016 strings).
- Per query: LaBSE top-5 by cosine, in rank order, plus the option `none of these`. One `choice` question: "Which listed Cloudflare API term or operation does the request mean? Pick 'none of these' if no option is what they mean." The request is the state. No option descriptions.
- Right: the pick is one of the query's accepted labels. Wrong: any other option, including any pick for a negative or near query. Abstain: `none of these`.
- Auto-pick: pick is not `none of these` and confidence (the pick's probability) is at or above a threshold. The zero-wrong threshold is the lowest one with no wrong auto-pick over all 170 queries.

## Results

| Kind | n | Label in LaBSE top 5 | Right | Abstain | Wrong | LaBSE top-1 (tolerance run) |
|---|---|---|---|---|---|---|
| typo | 50 | 46 | 46 | 3 | 1 | n/a |
| synonym | 50 | 31 | 25 | 0 | 25 | 15 |
| analogy | 24 | 6 | 5 | 8 | 11 | 1 |
| negative | 30 | 0 | n/a | 27 | 3 | n/a |
| near | 16 | 0 | n/a | 6 | 10 | n/a |

Negatives answered `none of these`: 27 of 30 (the three misses: "que horas são" to "by time", "resultados do benfica" to "results", "git push" to "push message", all at confidence 0.30 to 0.41). Near-misses (asks clfl must not run, such as "undo the last cache purge"): 6 of 16 abstained, 10 wrong, one at 0.84 ("muda a palavra-passe da conta" to "delete a user's passkey").

Of the cases where the right op was in the shortlist, the model picked it for 25 of 31 synonyms and 5 of 6 analogies. Of the 19 synonym and 18 analogy cases where the right op was not in the shortlist, it picked something anyway in 19 and 10 (it abstained in the other 8 analogies), so shortlist recall is the larger loss, not the decider.

Calibration (pick confidence, all 170 queries):

| Threshold | Auto-picks | Wrong |
|---|---|---|
| 0.50 | 79 | 16 |
| 0.70 | 54 | 7 |
| 0.80 | 41 | 5 |
| 0.8908 (zero wrong) | 18 | 0 |
| 0.90 | 13 | 0 |
| 0.95 | 2 | 0 |

At the zero-wrong threshold the model still resolves 6 of 50 synonyms, 0 of 24 analogies and 12 of 50 typos (typos are already handled by form evidence). The highest-confidence wrong picks are 0.89 ("remove a user from the account" to "delete a user", label "remove member"), 0.88 ("list my domains" to "list custom domains") and 0.84, so the zero-wrong margin is 0.0008 over the worst error: a different query set could move it. Right picks reach 0.96 but many sit between 0.3 and 0.9, overlapping the wrong ones.

Latency per decision: median 5.1 s, mean 7.1 s, max 47 s (the first call), bf16, 4 threads, bubble-gum at load average 60 from other builds. Model load 25 s. Not interactive on this CPU as run; a quiet machine with the fp32 torso would be faster (the library reports about 2x) but was not measured.

## Meaning for the cascade

- The hypothesis holds in part. As a re-ranker over the shortlist it lifts top-1 from 15/50 to 25/50 on synonyms and from 1/24 to 5/24 on analogies, and it says `none of these` for 27 of 30 unrelated asks. That is worth having for the ask-the-user stage: when it abstains or is below 0.9, ask.
- It is not a gate. Wrong picks reach 0.88 and 0.89, and picking among five when the answer is absent is its common failure (29 of 37 such synonym and analogy cases). Resolving without a question stays limited to form evidence plus a decider pick at 0.90 or more, which covered 5 of 50 synonyms here, and no write op should rely on it.
- Two cheap gains to test before spending more on the decider: widen the shortlist (recall at 5 is 31/50 and 6/24, the cap on everything above) and give options their summary and path as descriptions. Both are the next drills in docs/open.md #16 and #8.
- Cost: 4.4 GB model and about 5 s per decision on CPU is too much to run in-process per keystroke; it belongs on spirivia's `decide` op (docs/open.md #7) or behind the question, not before it.

## Caveats

- One run, one prompt, no option descriptions, rank order of options (position bias untested). The 170 queries and their labels are the hand-written set from the tolerance run.
- bf16 torso: the library says answers match fp32, not re-checked here.
