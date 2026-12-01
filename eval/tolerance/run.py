#!/usr/bin/env nix-shell
#! nix-shell -i python3 -p "python3.withPackages (p: [p.torch p.transformers p.rapidfuzz p.safetensors])" curl
"""Measure clfl's input-tolerance thresholds on Cloudflare's own vocabulary.

Usage: eval/tolerance/run.py            (downloads the spec into eval/tolerance/scratch/ once)
Writes eval/tolerance/scratch/results.json and prints the tables that RESULTS.md quotes.
"""
import json, os, re, statistics, subprocess, sys, time
from pathlib import Path

HERE = Path(__file__).resolve().parent
SCRATCH = HERE / "scratch"
SPEC_URL = "https://raw.githubusercontent.com/cloudflare/api-schemas/main/openapi.json"
MCP_URL = "https://mcp.cloudflare.com/.well-known/oauth-authorization-server"
LABSE_CFG = "https://huggingface.co/sentence-transformers/LaBSE/resolve/main/config.json"
LABSE = Path.home() / ".cache/huggingface/hub/models--sentence-transformers--LaBSE/snapshots"
POS = ("typo", "synonym", "analogy")


def fetch(url, dest):
    if not dest.exists():
        SCRATCH.mkdir(exist_ok=True)
        subprocess.run(["curl", "-sSfL", "-o", str(dest), url], check=True)
    return dest


def vocabulary():
    spec = json.load(open(fetch(SPEC_URL, SCRATCH / "openapi.json")))
    scopes = json.load(open(fetch(MCP_URL, SCRATCH / "mcp.json")))["scopes_supported"]
    src = {}
    def add(s, kind):
        s = s.strip()
        if s:
            src.setdefault(s.lower(), (s, kind))
    for path, item in spec["paths"].items():
        for seg in path.split("/"):
            if seg and not seg.startswith("{"):
                add(seg, "segment")
        for op in item.values():
            if not isinstance(op, dict):
                continue
            if op.get("summary"):
                add(op["summary"], "summary")
            for t in op.get("tags", []):
                add(t, "tag")
            for g in op.get("x-api-token-group") or []:
                add(g, "group")
    for s in scopes:
        add(s, "scope")
    keys = sorted(src)
    return keys, [src[k][1] for k in keys], len(spec["paths"])


def queries():
    out = []
    for line in open(HERE / "queries.tsv", encoding="utf-8"):
        if line.startswith("#") or not line.strip():
            continue
        qid, lang, kind, q, tgt = line.rstrip("\n").split("\t")
        out.append(dict(id=qid, lang=lang, kind=kind, q=q,
                        labels=set() if tgt == "none" else {t.strip().lower() for t in tgt.split("|")}))
    return out


def labse():
    import torch
    from transformers import AutoTokenizer, BertModel, BertConfig
    torch.set_num_threads(4)
    snap = next(LABSE.iterdir())
    cfg = BertConfig.from_dict(json.load(open(fetch(LABSE_CFG, SCRATCH / "labse_config.json"))))
    tok = AutoTokenizer.from_pretrained(snap)
    model = BertModel.from_pretrained(snap, config=cfg).eval()
    def embed(texts, bs=64):
        vs = []
        with torch.inference_mode():
            for i in range(0, len(texts), bs):
                b = tok(texts[i:i + bs], padding=True, truncation=True, max_length=64, return_tensors="pt")
                vs.append(torch.nn.functional.normalize(model(**b).pooler_output, dim=-1))
        return torch.cat(vs)
    return embed


def top2(scores, keys):
    order = sorted(range(len(scores)), key=lambda i: -scores[i])[:2]
    return [(keys[i], float(scores[i])) for i in order]


def band_stats(xs):
    if not xs:
        return None
    xs = sorted(xs)
    q = lambda p: xs[min(len(xs) - 1, int(p * len(xs)))]
    return dict(n=len(xs), min=xs[0], p10=q(0.10), median=statistics.median(xs), p90=q(0.90), max=xs[-1])


def analyse(rows, field):
    """rows: dicts with kind, labels, top (key, score), margin. field: 'score' or 'margin'."""
    def val(r):
        return r["top"][1] if field == "score" else r["margin"]
    true = [val(r) for r in rows if r["kind"] in POS and r["top"][0] in r["labels"]]
    noise = [val(r) for r in rows if not (r["kind"] in POS and r["top"][0] in r["labels"])]
    gap = (min(true) - max(noise)) if true and noise else None
    # S: lowest threshold with zero wrong auto-resolutions (wrong = resolves to a non-label, or anything for none)
    wrong_max = max([val(r) for r in rows if r["top"][0] not in r["labels"]], default=-1.0)
    s = wrong_max + 1e-4
    recall = {}
    for k in POS:
        ks = [r for r in rows if r["kind"] == k]
        if ks:
            recall[k] = sum(1 for r in ks if val(r) >= s and r["top"][0] in r["labels"]) / len(ks)
    return dict(true=band_stats(true), noise=band_stats(noise), gap=gap, disjoint=gap is not None and gap > 0,
                s_zero_wrong=s, recall_at_s=recall)


def at(rows, field, t):
    val = (lambda r: r["top"][1]) if field == "score" else (lambda r: r["margin"])
    res = [r for r in rows if val(r) >= t]
    wrong = [r["id"] for r in res if r["top"][0] not in r["labels"]]
    right = {k: sum(1 for r in res if r["kind"] == k and r["top"][0] in r["labels"]) for k in POS}
    return dict(threshold=t, resolved=len(res), wrong=wrong, right=right)


def main():
    keys, kinds, npaths = vocabulary()
    qs = queries()
    missing = [(q["id"], l) for q in qs for l in q["labels"] if l not in set(keys)]
    if missing:
        sys.exit(f"labels not in vocabulary: {missing}")
    vocab_counts = {k: kinds.count(k) for k in sorted(set(kinds))}
    print(f"vocabulary: {len(keys)} unique strings from {npaths} paths {vocab_counts}; {len(qs)} queries")

    from rapidfuzz import process
    from rapidfuzz.distance import JaroWinkler, DamerauLevenshtein
    result = dict(date=time.strftime("%Y-%m-%d"), vocab=len(keys), vocab_kinds=vocab_counts, queries=len(qs),
                  kinds={k: sum(q["kind"] == k for q in qs) for k in sorted({q["kind"] for q in qs})})
    per_query = {q["id"]: dict(q=q["q"], kind=q["kind"], lang=q["lang"]) for q in qs}

    for name, scorer in (("jaro_winkler", JaroWinkler.normalized_similarity),
                         ("damerau_levenshtein", DamerauLevenshtein.normalized_similarity)):
        rows, lat = [], []
        for q in qs:
            t0 = time.perf_counter()
            hits = process.extract(q["q"].lower(), keys, scorer=scorer, limit=2)
            lat.append((time.perf_counter() - t0) * 1000)
            rows.append(dict(id=q["id"], kind=q["kind"], labels=q["labels"], top=(hits[0][0], hits[0][1]),
                             margin=hits[0][1] - hits[1][1]))
            per_query[q["id"]][name] = [hits[0][0], round(hits[0][1], 4)]
        result[name] = dict(score=analyse(rows, "score"), margin=analyse(rows, "margin"),
                            at_0_90=at(rows, "score", 0.90),
                            latency_ms=dict(median=statistics.median(lat), max=max(lat)))
        result[name]["typo_only"] = analyse([r for r in rows if r["kind"] in ("typo", "negative", "near")], "score")

    t0 = time.perf_counter()
    embed = labse()
    load_s = time.perf_counter() - t0
    import hashlib, torch
    cache = SCRATCH / f"labse-{hashlib.sha256(chr(10).join(keys).encode()).hexdigest()[:16]}.pt"
    t0 = time.perf_counter()
    if cache.exists():
        V = torch.load(cache)
    else:
        V = embed(keys)
        torch.save(V, cache)
    pool_s = time.perf_counter() - t0
    embed(["warm up"])
    rows, lat, hit5 = [], [], {}
    for q in qs:
        t0 = time.perf_counter()
        sims = (V @ embed([q["q"]])[0]).tolist()
        lat.append((time.perf_counter() - t0) * 1000)
        (k1, s1), (k2, s2) = top2(sims, keys)
        top5 = [keys[i] for i in sorted(range(len(sims)), key=lambda i: -sims[i])[:5]]
        hit5[q["kind"]] = hit5.get(q["kind"], 0) + bool(q["labels"] & set(top5))
        rows.append(dict(id=q["id"], kind=q["kind"], labels=q["labels"], top=(k1, s1), margin=s1 - s2))
        per_query[q["id"]]["labse"] = [k1, round(s1, 4), round(s1 - s2, 4)]
    sem = [r for r in rows if r["kind"] in ("synonym", "analogy", "negative", "near")]
    result["labse"] = dict(score=analyse(rows, "score"), margin=analyse(rows, "margin"),
                           meaning_only_score=analyse(sem, "score"), meaning_only_margin=analyse(sem, "margin"),
                           top5_hits=hit5, load_s=load_s, pool_embed_s=pool_s,
                           latency_ms=dict(median=statistics.median(lat), max=max(lat)))
    # Summaries-only pool: the 'op summaries' measure of docs/open.md #5. Positives are the meaning
    # queries with at least one summary among their labels; every negative and near query is noise.
    idx = [i for i, k in enumerate(kinds) if k == "summary"]
    skeys = [keys[i] for i in idx]
    S = V[idx]
    sset = set(skeys)
    srows, shit5 = [], {}
    for q in qs:
        if q["kind"] in ("synonym", "analogy") and not (q["labels"] & sset):
            continue
        if q["kind"] == "typo":
            continue
        sims = (S @ embed([q["q"]])[0]).tolist()
        (k1, s1), (k2, s2) = top2(sims, skeys)
        top5 = [skeys[i] for i in sorted(range(len(sims)), key=lambda i: -sims[i])[:5]]
        shit5[q["kind"]] = shit5.get(q["kind"], 0) + bool(q["labels"] & set(top5))
        srows.append(dict(id=q["id"], kind=q["kind"], labels=q["labels"], top=(k1, s1), margin=s1 - s2))
        per_query[q["id"]]["labse_summaries"] = [k1, round(s1, 4), round(s1 - s2, 4)]
    result["labse_summaries"] = dict(pool=len(skeys), score=analyse(srows, "score"), margin=analyse(srows, "margin"),
                                     right_top1={k: sum(1 for r in srows if r["kind"] == k and r["top"][0] in r["labels"])
                                                 for k in ("synonym", "analogy")},
                                     top5_hits=shit5, n={k: sum(1 for r in srows if r["kind"] == k) for k in ("synonym", "analogy", "negative", "near")})
    result["per_query"] = per_query
    SCRATCH.mkdir(exist_ok=True)
    json.dump(result, open(SCRATCH / "results.json", "w"), indent=1, ensure_ascii=False, default=list)
    print(json.dumps({k: v for k, v in result.items() if k != "per_query"}, indent=1, default=list))


if __name__ == "__main__":
    main()
