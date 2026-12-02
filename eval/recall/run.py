#!/usr/bin/env nix-shell
#! nix-shell -i python3 -p "python3.withPackages (p: [p.torch p.transformers p.rapidfuzz p.safetensors p.huggingface-hub])" curl
"""Shortlist recall for meaning queries on Cloudflare's vocabulary: which cheap change raises recall@k.

Usage: eval/recall/run.py     (spec and small models go to eval/recall/scratch/, which git ignores)
Prints progress with timestamps and writes scratch/results.json plus the tables RESULTS.md quotes.
"""
import hashlib, importlib.util, json, math, os, re, statistics, sys, time
from collections import Counter, defaultdict
from pathlib import Path

HERE = Path(__file__).resolve().parent
SCRATCH = HERE / "scratch"
SCRATCH.mkdir(exist_ok=True)
os.environ.setdefault("HF_HOME", str(SCRATCH / "hf"))
T0 = time.time()


def log(*a):
    print(f"[{time.time() - T0:7.1f}s]", *a, flush=True)


spec = importlib.util.spec_from_file_location("tol", HERE.parent / "tolerance" / "run.py")
tol = importlib.util.module_from_spec(spec)
spec.loader.exec_module(tol)
tol.SCRATCH = SCRATCH  # spec, MCP scopes and LaBSE config are fetched here

import torch
torch.set_num_threads(4)
from transformers import AutoTokenizer, AutoModel, AutoModelForSequenceClassification

KS = (1, 5, 10, 20)
MEANING = ("synonym", "analogy")
NEG = ("negative", "near")


def load_queries(path):
    out = []
    for line in open(path, encoding="utf-8"):
        if line.startswith("#") or not line.strip():
            continue
        qid, lang, kind, q, tgt = line.rstrip("\n").split("\t")
        if kind == "typo":
            continue
        out.append(dict(id=qid, lang=lang, kind=kind, q=q,
                        labels=set() if tgt == "none" else {t.strip().lower() for t in tgt.split("|")}))
    return out


# ---------------------------------------------------------------- option text
def rich_texts(keys, kinds):
    """For each operation summary: summary + tags + path nouns + token groups. Other strings stay bare."""
    sp = json.load(open(SCRATCH / "openapi.json"))
    meta = defaultdict(lambda: dict(tags=[], nouns=[], groups=[]))
    for path, item in sp["paths"].items():
        nouns = [s.replace("_", " ").replace("-", " ") for s in path.split("/") if s and not s.startswith("{")]
        for op in item.values():
            if not isinstance(op, dict) or not op.get("summary"):
                continue
            m = meta[op["summary"].strip().lower()]
            for t in op.get("tags", []):
                m["tags"].append(t)
            m["nouns"] += nouns
            for g in op.get("x-api-token-group") or []:
                m["groups"].append(g)
    out = []
    for k, kind in zip(keys, kinds):
        m = meta.get(k)
        if kind != "summary" or not m:
            out.append(k)
            continue
        uniq = lambda xs: list(dict.fromkeys(x.lower() for x in xs))
        nouns = [n for n in uniq(m["nouns"]) if n not in ("accounts", "zones", "client", "v4")] or uniq(m["nouns"])
        parts = [k, "; ".join(uniq(m["tags"])[:3]), " ".join(nouns[:8]), "; ".join(uniq(m["groups"])[:3])]
        out.append(". ".join(p for p in parts if p))
    return out


# ---------------------------------------------------------------- synonym table
def load_table():
    rows = []
    for line in open(HERE / "synonyms.tsv", encoding="utf-8"):
        if line.startswith("#") or not line.strip():
            continue
        pat, canon = line.rstrip("\n").split("\t")
        rows.append((re.compile(rf"(?i)\b(?:{pat})\b"), canon))
    return rows


def expand(q, table):
    add = [c for rx, c in table if rx.search(q)]
    return q + (" (" + "; ".join(dict.fromkeys(add)) + ")" if add else "")


# ---------------------------------------------------------------- embedders
MODELS = {
    # name: (hf id, pooling, query prefix, passage prefix)
    "labse": (None, "pooler", "", ""),
    "e5-small": ("intfloat/multilingual-e5-small", "mean", "query: ", "passage: "),
    "granite-107m": ("ibm-granite/granite-embedding-107m-multilingual", "cls", "", ""),
    "mMiniLM-L12": ("sentence-transformers/paraphrase-multilingual-MiniLM-L12-v2", "mean", "", ""),
}
RERANKER = "cross-encoder/mmarco-mMiniLMv2-L12-H384-v1"


def model_dir(hf_id):
    from huggingface_hub import snapshot_download
    return snapshot_download(hf_id, allow_patterns=["*.json", "*.txt", "*.model", "model.safetensors", "tokenizer*"])


def size_mb(path):
    return round(sum(f.stat().st_size for f in Path(path).rglob("*") if f.is_file()) / 2**20)


def embedder(name):
    hf_id, pool, qp, pp = MODELS[name]
    if name == "labse":
        snap = next(tol.LABSE.iterdir())
        from transformers import BertConfig, BertModel
        cfg = BertConfig.from_dict(json.load(open(tol.fetch(tol.LABSE_CFG, SCRATCH / "labse_config.json"))))
        tok, model, path = AutoTokenizer.from_pretrained(snap), BertModel.from_pretrained(snap, config=cfg), snap
    else:
        path = model_dir(hf_id)
        tok, model = AutoTokenizer.from_pretrained(path), AutoModel.from_pretrained(path, dtype=torch.float32)
    model.eval()

    def embed(texts, prefix, bs=64, tag=""):
        vs, last = [], time.time()
        with torch.inference_mode():
            for i in range(0, len(texts), bs):
                b = tok([prefix + t for t in texts[i:i + bs]], padding=True, truncation=True, max_length=128,
                        return_tensors="pt")
                o = model(**b)
                if pool == "pooler":
                    v = o.pooler_output
                elif pool == "cls":
                    v = o.last_hidden_state[:, 0]
                else:
                    m = b["attention_mask"].unsqueeze(-1).float()
                    v = (o.last_hidden_state * m).sum(1) / m.sum(1)
                vs.append(torch.nn.functional.normalize(v, dim=-1))
                if time.time() - last > 60:
                    log(f"  {tag} {i + bs}/{len(texts)}")
                    last = time.time()
        return torch.cat(vs)
    return embed, qp, pp, size_mb(path)


def pool_vectors(name, embed, pp, texts, tag):
    h = hashlib.sha256((name + pp + "\n".join(texts)).encode()).hexdigest()[:16]
    f = SCRATCH / f"emb-{name}-{h}.pt"
    if f.exists():
        return torch.load(f)
    t0 = time.time()
    V = embed(texts, pp, tag=f"{name} {tag}")
    torch.save(V, f)
    log(f"  embedded {len(texts)} {tag} texts with {name} in {time.time() - t0:.0f}s")
    return V


# ---------------------------------------------------------------- BM25
TOK = re.compile(r"[a-z0-9à-ÿ]+")


class BM25:
    def __init__(self, docs, k1=1.2, b=0.75):
        self.docs = [Counter(TOK.findall(d.lower())) for d in docs]
        self.len = [sum(d.values()) for d in self.docs]
        self.avg = sum(self.len) / len(self.len)
        df = Counter(t for d in self.docs for t in d)
        n = len(docs)
        self.idf = {t: math.log(1 + (n - f + 0.5) / (f + 0.5)) for t, f in df.items()}
        self.post = defaultdict(list)
        for i, d in enumerate(self.docs):
            for t, f in d.items():
                self.post[t].append((i, f))
        self.k1, self.b = k1, b

    def scores(self, q):
        s = torch.zeros(len(self.docs))
        for t in set(TOK.findall(q.lower())):
            for i, f in self.post.get(t, ()):
                s[i] += self.idf[t] * f * (self.k1 + 1) / (f + self.k1 * (1 - self.b + self.b * self.len[i] / self.avg))
        return s


def rrf(*score_rows, k=60):
    out = torch.zeros_like(score_rows[0])
    for s in score_rows:
        ranks = torch.empty_like(s)
        ranks[torch.argsort(s, descending=True)] = torch.arange(len(s), dtype=s.dtype)
        out += 1.0 / (k + 1 + ranks)
    return out


# ---------------------------------------------------------------- metrics
def evaluate(qs, rows, keys, lat):
    """rows: one score tensor per query over keys. Returns recall@k per meaning kind and negatives kept out."""
    res = dict(n={k: sum(q["kind"] == k for q in qs) for k in MEANING + NEG})
    top1 = []
    for kk in MEANING:
        res[kk] = {f"@{k}": 0 for k in KS}
    for q, s in zip(qs, rows):
        order = torch.argsort(s, descending=True)[:max(KS)].tolist()
        top1.append(float(s[order[0]]))
        if q["kind"] in MEANING:
            for k in KS:
                res[q["kind"]][f"@{k}"] += bool(q["labels"] & {keys[i] for i in order[:k]})
    # Negatives kept out: negatives and near-misses whose top-1 score is below the score that still
    # admits 90% of the meaning queries (the shortlist is shown to the decider for those 90%).
    pos = sorted(t for q, t in zip(qs, top1) if q["kind"] in MEANING)
    cut = pos[int(0.1 * len(pos))]
    res["neg_out"] = sum(1 for q, t in zip(qs, top1) if q["kind"] in NEG and t < cut)
    res["neg_n"] = sum(1 for q in qs if q["kind"] in NEG)
    res["lat_ms"] = round(statistics.median(lat), 1) if lat else None
    return res


def main():
    keys, kinds, npaths = tol.vocabulary()
    rich = rich_texts(keys, kinds)
    kset = set(keys)
    splits = dict(main=load_queries(HERE.parent / "tolerance" / "queries.tsv"), holdout=load_queries(HERE / "holdout.tsv"))
    for name, qs in splits.items():
        bad = [(q["id"], l) for q in qs for l in q["labels"] if l not in kset]
        if bad:
            sys.exit(f"{name}: labels not in vocabulary: {bad}")
    allq = splits["main"] + splits["holdout"]
    table = load_table()
    texts = {"bare": [q["q"] for q in allq], "table": [expand(q["q"], table) for q in allq]}
    log(f"vocabulary {len(keys)} strings from {npaths} paths; {len(allq)} meaning/negative queries; "
        f"{sum(1 for q in allq if texts['table'][allq.index(q)] != q['q'])} expanded by the table")
    log("example rich option:", next(r for r, k in zip(rich, kinds) if k == "summary" and "dns record" in r.lower()))

    scores = {}   # method -> list of score tensors (one per query in allq)
    lat = {}      # method -> per-query latency in ms
    footprint = {}

    bm = {"bare": BM25(keys), "rich": BM25(rich)}
    for opt in ("bare", "rich"):
        for qv in ("bare", "table"):
            m = f"bm25 {opt} opts, {qv} query"
            ls, rows = [], []
            for t in texts[qv]:
                t0 = time.perf_counter()
                rows.append(bm[opt].scores(t))
                ls.append((time.perf_counter() - t0) * 1000)
            scores[m], lat[m] = rows, ls
    log("bm25 done")

    for name in MODELS:
        log(f"model {name}: loading")
        t0 = time.time()
        embed, qp, pp, mb = embedder(name)
        footprint[name] = dict(mb=mb, load_s=round(time.time() - t0, 1))
        V = {opt: pool_vectors(name, embed, pp, rich if opt == "rich" else keys, opt) for opt in ("bare", "rich")}
        embed(["warm up"], qp)
        for qv in ("bare", "table"):
            Q, ls = [], []
            for t in texts[qv]:
                t0 = time.perf_counter()
                Q.append(embed([t], qp)[0])
                ls.append((time.perf_counter() - t0) * 1000)
            for opt in ("bare", "rich"):
                m = f"{name} {opt} opts, {qv} query"
                scores[m] = [V[opt] @ v for v in Q]
                lat[m] = ls
        log(f"model {name}: done ({mb} MB)")
        del embed, V

    # Hybrid: reciprocal-rank fusion of each dense run with BM25 over the same option text and query
    for name in MODELS:
        for opt in ("bare", "rich"):
            for qv in ("bare", "table"):
                d, b = f"{name} {opt} opts, {qv} query", f"bm25 {opt} opts, {qv} query"
                m = f"rrf({name}+bm25) {opt} opts, {qv} query"
                scores[m] = [rrf(x, y) for x, y in zip(scores[d], scores[b])]
                lat[m] = [x + y for x, y in zip(lat[d], lat[b])]

    # Cross-encoder re-rank of the top 20 of the best cheap retrievers
    log(f"reranker {RERANKER}: loading")
    path = model_dir(RERANKER)
    footprint["mmarco-xenc"] = dict(mb=size_mb(path))
    rtok = AutoTokenizer.from_pretrained(path)
    rmod = AutoModelForSequenceClassification.from_pretrained(path, dtype=torch.float32).eval()
    def recall5(m, split="main"):
        qs = splits[split]
        r = evaluate(qs, scores[m][:len(qs)] if split == "main" else scores[m][len(splits["main"]):], keys, [])
        return r["synonym"]["@5"] + r["analogy"]["@5"]
    bases = sorted((m for m in scores if not m.startswith("xenc")), key=recall5, reverse=True)[:3]
    log("re-ranking the top 20 of:", bases)
    for base in bases:
        m = f"xenc over [{base}]"
        rows, ls = [], []
        qv = "table" if base.endswith("table query") else "bare"
        opts = rich if " rich opts" in base else keys
        for qi, (q, s) in enumerate(zip(allq, scores[base])):
            top = torch.argsort(s, descending=True)[:20].tolist()
            t0 = time.perf_counter()
            with torch.inference_mode():
                b = rtok([q["q"]] * len(top), [opts[i] for i in top], padding=True, truncation=True, max_length=192,
                         return_tensors="pt")
                logit = rmod(**b).logits[:, 0]
            ls.append(lat[base][qi] + (time.perf_counter() - t0) * 1000)
            new = torch.full((len(s),), -1e9)
            new[top] = logit.float()
            rows.append(new)
        scores[m], lat[m] = rows, ls
        log(f"  {m} done")

    n = len(splits["main"])
    result = dict(date=time.strftime("%Y-%m-%d"), vocab=len(keys), footprint=footprint, methods={})
    for m in scores:
        result["methods"][m] = {sp: evaluate(qs, scores[m][:n] if sp == "main" else scores[m][n:], keys,
                                             lat[m][:n] if sp == "main" else lat[m][n:])
                                for sp, qs in splits.items()}
    json.dump(result, open(SCRATCH / "results.json", "w"), indent=1)

    def line(m, r):
        h = r["holdout"]
        return (f"| {m} | {r['main']['synonym']['@5']}/{r['main']['analogy']['@5']} | "
                f"{r['main']['synonym']['@10']}/{r['main']['analogy']['@10']} | "
                f"{r['main']['synonym']['@20']}/{r['main']['analogy']['@20']} | "
                f"{r['main']['neg_out']}/{r['main']['neg_n']} | {h['synonym']['@5']}/{h['analogy']['@5']} | "
                f"{h['synonym']['@10']}/{h['analogy']['@10']} | {h['neg_out']}/{h['neg_n']} | {r['main']['lat_ms']} |")
    nm, nh = splits["main"], splits["holdout"]
    print(f"\n| Method | main r@5 syn/ana (of {sum(q['kind']=='synonym' for q in nm)}/{sum(q['kind']=='analogy' for q in nm)}) "
          f"| r@10 | r@20 | neg out | holdout r@5 (of {sum(q['kind']=='synonym' for q in nh)}/{sum(q['kind']=='analogy' for q in nh)}) "
          f"| holdout r@10 | holdout neg out | ms/query |\n|---|---|---|---|---|---|---|---|---|")
    for m in sorted(result["methods"], key=lambda m: -(result["methods"][m]["main"]["synonym"]["@5"] + result["methods"][m]["main"]["analogy"]["@5"])):
        print(line(m, result["methods"][m]))
    print("\nfootprint:", json.dumps(footprint))
    log("done")


if __name__ == "__main__":
    main()
