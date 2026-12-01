# Input tolerance on Cloudflare's vocabulary

Date: 2026-12-01. Machine: bubble-gum (Framework 13 AMD), CPU only, 4 torch threads.
Rerun: `eval/tolerance/run.py` (nix-shell shebang; downloads the spec into the ignored `eval/tolerance/scratch/`).

## Question

clfl's admission thresholds (design.md section 4) came from Memoria's vocabulary: Jaro-Winkler >= 0.90 on
233 strings, and LaBSE fp16 meaning evidence allowed to auto-run reads because its synonym and noise bands
were disjoint by +0.0461. Do they hold on Cloudflare's words?

## Method

- **Vocabulary**: 6016 unique strings (case-insensitive) from the public spec
  (`cloudflare/api-schemas` `openapi.json`, 2454 paths) and the MCP server's `scopes_supported`:
  3590 operation summaries, 1130 path segments, 531 tags, 360 `x-api-token-group` names, 405 scopes.
- **Queries**: `queries.tsv`, 170 labelled queries, EN and PT-PT. 50 typos of real names (segments,
  summaries, token groups, scopes), 50 synonyms ("list my domains", "apaga o registo dns"), 24 analogies
  ("point www at my server", "nuke the cache"), 30 unrelated negatives, 16 near-but-wrong (operations
  Cloudflare does not have: "rename a zone", "undo the last cache purge"). Each positive lists the
  acceptable vocabulary strings; the script refuses to run if a label is not in the vocabulary.
- **Evidence**: for every query, the top-1 and top-2 vocabulary strings by
  - form: Jaro-Winkler and normalized Damerau-Levenshtein similarity (rapidfuzz), lowercased;
  - meaning: LaBSE (`sentence-transformers/LaBSE`, pooler output, L2 normalized, fp32) cosine, over the
    whole vocabulary and again over the 3590 summaries alone.
- **Bands**: true = positives whose top-1 is a label; noise = every negative and near query, plus every
  positive whose top-1 is wrong. Gap = min(true) minus max(noise); disjoint when the gap is positive.
  Measured on the top-1 score and on the margin (top-1 minus top-2).
- **S (zero wrong)**: the lowest threshold at which nothing resolves to a wrong string. A wrong
  auto-resolution is any query whose top-1 is not one of its labels (for negatives: any top-1 at all).

## Form evidence

| Measure | True band (n, min / median / max) | Noise max | Gap | S, zero wrong | Typo recall at S |
|---|---|---|---|---|---|
| Jaro-Winkler, all 170 | 53, 0.900 / 0.975 / 0.991 | 0.9314 | -0.031 | 0.9315 | 49/50 |
| Jaro-Winkler, typos vs negatives only | 50, 0.917 / 0.978 / 0.991 | 0.8915 | +0.026 | 0.8916 | 50/50 |
| Damerau-Levenshtein, all 170 | 58, 0.500 / 0.889 / 0.957 | 0.7500 | -0.250 | 0.7501 | 49/50 |
| Damerau-Levenshtein, typos vs negatives only | 50, 0.750 / 0.900 / 0.957 | 0.6154 | +0.135 | 0.6155 | 50/50 |

At Memoria's Jaro-Winkler 0.90, two queries resolve wrongly, both multi-word synonyms that look like another
operation:

| Query | Top-1 | JW |
|---|---|---|
| list kv stores | list k2 streams | 0.9314 |
| list storage buckets | list store secrets | 0.9033 |

Damerau-Levenshtein at 0.90 lets nothing wrong through but catches only 27 of 50 typos; its zero-wrong
threshold 0.75 catches 49 of 50. The one typo Jaro-Winkler misses at 0.9315 is "wokers" (0.9175).

Latency, one query against all 6016 strings, median / max: Jaro-Winkler 0.9 / 8.9 ms,
Damerau-Levenshtein 15.1 / 39.5 ms.

**Verdict, form**: the rule holds, the number moves. Raise S_ID from 0.90 to **0.93** for Jaro-Winkler on
this vocabulary. Typo bands alone are disjoint for both measures; Damerau-Levenshtein has five times the gap
(+0.135 against +0.026), so it is the better second check for multi-word input. Zone and record names
from a real account are not in this set (see open question 5).

## Meaning evidence (LaBSE)

| Pool and measure | True band (n, min / median / max) | Noise max | Gap | S, zero wrong | Recall at S |
|---|---|---|---|---|---|
| whole vocabulary, cosine (synonym, analogy vs negatives) | 20, 0.649 / 0.882 / 0.971 | 0.9017 | **-0.253** | 0.9018 | synonyms 7/50, analogies 0/24 |
| whole vocabulary, margin | 20, 0.001 / 0.087 / 0.191 | 0.1761 | **-0.175** | 0.1762 | synonyms 1/50 |
| summaries only, cosine | 16, 0.649 / 0.833 / 0.949 | 0.9017 | **-0.253** | 0.9018 | synonyms 4/50 |
| summaries only, margin | 16, 0.001 / 0.068 / 0.166 | 0.2619 | **-0.261** | 0.2620 | 0/50 |

Top-1 right: 15 of 50 synonyms and 1 of 24 analogies (summaries pool). Right answer anywhere in the
top 5: **31 of 50 synonyms, 6 of 24 analogies** (same in both pools).

The noise that sits highest is wrong but plausible, which is the dangerous kind:

| Query | LaBSE top-1 | Cosine |
|---|---|---|
| lista as zonas | List Regions | 0.902 |
| renova o token | Update a Token | 0.899 |
| cria uma base de dados | Create a Dataset | 0.872 |
| desfaz a purga da cache (no such operation) | Cache Purge | 0.823 |
| rename a zone (no such operation) | Rename a namespace | 0.790 |

LaBSE works for close translations and verb swaps ("balanceadores de carga" to Load Balancers 0.956,
"apaga o registo dns" to Delete DNS Record 0.901, "remove the worker" to Delete Worker 0.923) and fails on
Cloudflare's own nouns ("domain" for zone, "serverless functions" for workers) and on every analogy except
"throw away the bucket".

Latency per query (one embed plus a 6016 x 768 dot product): median 86 ms, max 390 ms in the first run;
798 ms median in the final run, which shared the CPU with other jobs (load average near 40). Model load
11 to 56 s; embedding the vocabulary once 155 s (cached by vocabulary hash afterwards).

**Verdict, meaning**: Memoria's +0.0461 does **not** transfer. On Cloudflare's vocabulary the synonym and
noise bands overlap by 0.25 in cosine and 0.17 in margin, so by the Memoria rule meaning evidence may not
auto-run anything, reads included. It is still useful as a candidate generator: its top 5 holds the right
operation for 62% of synonyms, which is what stage 4 (decision) needs.

## Deciding numbers

| | Memoria | Cloudflare (this run) |
|---|---|---|
| Form S_ID, Jaro-Winkler | 0.90 | **0.9315** (zero wrong, 49/50 typos) |
| Form, Damerau-Levenshtein | not measured | **0.7501** (zero wrong, 49/50 typos) |
| Meaning noise gap, LaBSE | +0.0461 | **-0.253** cosine, **-0.175** margin |
| Meaning may auto-run reads | yes | **no** |
