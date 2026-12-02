# Shortlist recall for meaning queries

Date: 2026-12-02. Machine: bubble-gum, CPU only, 4 torch threads, load average 20 to 30 from other jobs (latencies are upper bounds).
Rerun: `eval/recall/run.py` (nix-shell shebang, about 25 minutes cold, 20 with cached embeddings). Full table of 39 methods: `eval/recall/scratch/results.json` and the end of `scratch/run.log` (ignored).

## Question

LaBSE's top 5 holds the right Cloudflare operation for only 31 of 50 synonyms and 6 of 24 analogies (eval/tolerance), and the decider (eval/decide) re-ranks well only when the right operation is present. Which cheap change raises recall@k without pulling unrelated asks closer?

## Method

- Pool: the same 6016 vocabulary strings as eval/tolerance. Queries: the 124 non-typo queries of `eval/tolerance/queries.tsv` (main: 50 synonym, 24 analogy, 46 negative or near-but-wrong) and `holdout.tsv`, 28 queries (12 synonym, 8 analogy, 8 negative or near) written **after** `synonyms.tsv` was frozen in commit 8524f77. Hit at k: an accepted label is among the top k strings.
- Neg out: negatives and near-misses whose top-1 score falls below the score that still lets 90% of the meaning queries through (higher is better). It is a proxy for how far unrelated asks sit from the vocabulary; the cascade's real negative gate is the decider's `none of these`.
- Options: **bare** (the string) or **rich** (each summary plus its tags, path nouns and token groups, for example "batch dns records. dns records for a zone. dns records batch. dns write"). Queries: **bare** or **table** (the query plus the canonical terms of every `synonyms.tsv` row that matches, 41 rows, EN and PT-PT).
- Retrievers: LaBSE (1.8 GB, the incumbent), `intfloat/multilingual-e5-small` (MIT, 491 MB), `ibm-granite/granite-embedding-107m-multilingual` (Apache-2.0, 218 MB, fp32), `paraphrase-multilingual-MiniLM-L12-v2` (Apache-2.0, 476 MB), BM25 (k1 1.2, b 0.75), and reciprocal-rank fusion (k 60) of each embedder with BM25. Re-ranker: `cross-encoder/mmarco-mMiniLMv2-L12-H384-v1` (Apache-2.0, 470 MB) over the top 20 of the three best retrievers. Larger multilingual options (bge-m3, granite-278m, e5-base, bge-reranker-v2-m3) are over the 1 GB cap; jina-reranker-v2 is non-commercial.

## Results

Recall shown as synonyms/analogies. Main: of 50/24. Holdout: of 12/8.

| Method | main r@5 | r@10 | r@20 | neg out (of 46) | holdout r@5 | holdout r@10 | neg out (of 8) | ms/query |
|---|---|---|---|---|---|---|---|---|
| LaBSE, bare, bare (baseline) | 31/6 | 34/7 | 43/9 | 13 | 9/2 | 10/3 | 2 | 182 |
| LaBSE, rich opts | 16/3 | 19/4 | 26/5 | 12 | 2/1 | 3/1 | 2 | 182 |
| LaBSE, table query | 45/15 | 47/17 | 49/20 | 22 | 10/2 | 10/2 | 1 | 299 |
| LaBSE + BM25 fused | 23/5 | 32/6 | 38/7 | 5 | 9/2 | 9/2 | 3 | 183 |
| LaBSE + BM25 fused, rich opts, table query | 39/20 | 42/22 | 48/22 | 26 | 7/1 | 8/1 | 3 | 307 |
| granite-107m, bare | 28/4 | 32/8 | 37/9 | 15 | 9/2 | 10/3 | 2 | 93 |
| granite-107m, table query | **48/17** | 49/17 | 50/19 | 19 | **10/2** | 10/2 | 1 | 87 |
| granite-107m + BM25, rich opts, table query | 42/22 | 44/24 | 49/24 | 33 | 9/0 | 10/1 | 3 | 99 |
| e5-small, bare | 24/2 | 27/6 | 29/7 | 11 | 5/2 | 7/2 | 2 | 259 |
| e5-small, table query | 47/16 | 49/18 | 50/19 | 31 | 7/2 | 9/2 | 2 | 160 |
| MiniLM-L12, bare | 25/3 | 28/5 | 32/6 | 18 | 8/1 | 10/1 | 3 | 182 |
| BM25, bare | 13/3 | 14/5 | 18/5 | 0 | 4/0 | 5/1 | 0 | 0.6 |
| BM25, table query | 37/17 | 40/19 | 43/20 | 27 | 5/0 | 6/1 | 3 | 5 |
| cross-encoder over granite, table query top 20 | 31/6 | 37/13 | 50/19 | n/a | 6/1 | 7/2 | n/a | 657 |
| cross-encoder over granite+BM25 rich table top 20 | 34/12 | 39/17 | 49/24 | n/a | 5/0 | 7/0 | n/a | 1547 |

(The cross-encoder's logits are on another scale, so its neg-out figure is not comparable and is omitted.)

## Threads

- **(a) Rich option text. CLOSED: it hurts.** Every dense model loses recall when a summary is embedded with its tags, path nouns and groups (LaBSE 31/6 to 16/3, holdout 9/2 to 2/1). The extra nouns pull every summary in a product toward the same point, so the verb and object that tell operations apart get diluted. It helps only inside a lexical fusion with the table (analogies 22/24 at r@5), and that gain is gone on the holdout (0/8).
- **(b) Synonym and analogy table. CLOSED: the main-set gain is overfit.** On the queries the table was written from, it lifts LaBSE from 31/6 to 45/15 and granite to 48/17. On the 20 holdout meaning queries it adds one synonym at most (LaBSE 9/2 to 10/2, granite 9/2 to 10/2) and nothing on analogies. It also pulls some unrelated asks up (holdout neg out 2 to 1). A table is cheap (under 1 ms) and harmless for the words it covers (zone/domain, registo/record), but writing it against the eval set measures the author, not the method. Keep it only as a small hand-kept glossary of Cloudflare's own nouns, not as the lever for recall.
- **(c) Wider k. CLOSED for recall, OPEN for the decider.** Recall grows with k and generalises: LaBSE bare goes from 31/6 at 5 to 34/7 at 10 and 43/9 at 20, holdout 9/2 to 10/3 at 10. It is the only change that lifts both splits without a hand-written table. Whether the Strands Decider still abstains on negatives and picks right among 10 or 20 options is not measured. Next drill: rerun `eval/decide/run.sh` with the LaBSE top 10 and top 20 and compare right, wrong and `none of these` per kind.
- **(d) Hybrid BM25 plus dense. CLOSED: it hurts without the table.** Plain BM25 finds 13/3; fused with LaBSE it drags recall down (31/6 to 23/5), because PT-PT and paraphrased queries share almost no tokens with Cloudflare's English. Its only gains ride on the overfit table.
- **(e) Another small embedder or a cross-encoder. CLOSED: no better recall, granite-107m is cheaper.** Without the table no small model beats LaBSE on the main set (granite 28/4, e5 24/2, MiniLM 25/3), and granite-107m ties it on the holdout (9/2 at r@5, 10/3 at r@10) at 218 MB against 1.8 GB and half the latency. That makes it a footprint swap worth a second look, not a recall lever. The mMARCO cross-encoder makes top 5 worse on every base (granite with table 48/17 to 31/6) and costs 0.6 to 1.5 s per query: it was trained on web passages, not on short API summaries.
- **(f) Query expansion through the shared engine (Granite 3B). OPEN.** The cheap levers leave holdout analogies at 2 or 3 of 8, so the analogy gap stays open, and an LLM paraphrase into Cloudflare's terms is the remaining candidate the brief allows. Next drill: add a `generate` call to `spirivia-gpud` (under `flock /run/user/1000/agents-gpu.lock`) that rewrites the ask into "verb + Cloudflare noun", embed the rewrite with LaBSE, and measure recall@10 on both splits.

## Recommendation

1. Raise the shortlist to the **top 10** (or 20) from LaBSE on bare summaries, unchanged otherwise. It is the only lever that generalises to unseen queries and it costs nothing at retrieval. Gate it on the decider rerun in (c) before relying on it.
2. Do not embed rich option text, do not fuse BM25, do not add the mMARCO re-ranker.
3. Treat a synonym table as a glossary, not a fix: its measured holdout gain is at most one query in 20.
4. Analogies remain the gap (2 to 3 of 8 on the holdout at any k up to 10). Drill (f) next.

## Caveats

- The holdout has 20 meaning queries, so one query moves it by 5 to 12 points. It shows the table does not generalise, but it cannot rank close methods.
- One author wrote both query sets, the table and the labels.
- granite-107m's config defaults to bf16; the run forces fp32 (the bf16 first run was discarded).

## Models

Downloaded for this run into `eval/recall/scratch/hf` and deleted after it: e5-small, granite-107m, MiniLM-L12 and the mMARCO cross-encoder. clfl does not use any of them yet. LaBSE stays in `~/.cache/huggingface` (it was already there and clfl uses it).
