"""Widen-the-shortlist eval: Strands Decider 2B over LaBSE top-k (k = 5, 10, 20) plus 'none of these'.

Run through `eval/decide/run.sh k` (decide) or `eval/decide/run.sh k report`. Queries: eval/tolerance/queries.tsv
(without typos, which form evidence handles) and eval/recall/holdout.tsv. Resumable rows in scratch/decisions-k.jsonl.
"""
import hashlib, importlib.util, json, statistics, sys, time
from pathlib import Path

HERE = Path(__file__).resolve().parent
SCRATCH = HERE / "scratch"
CKPT = "StrandsAgents/strands-decider-2B-hobson-v19"
NONE = "none of these"
KS = (5, 10, 20)
QUESTION = ("The user asked for something in the Cloudflare API. Which listed Cloudflare API term "
            "or operation does the request mean? Pick 'none of these' if no option is what they mean.")
OUT = SCRATCH / "decisions-k.jsonl"

spec = importlib.util.spec_from_file_location("tol", HERE.parent / "tolerance" / "run.py")
tol = importlib.util.module_from_spec(spec)
spec.loader.exec_module(tol)
tol.SCRATCH = SCRATCH


def load_queries():
    qs = []
    for f in (HERE.parent / "tolerance" / "queries.tsv", HERE.parent / "recall" / "holdout.tsv"):
        for line in open(f, encoding="utf-8"):
            if line.startswith("#") or not line.strip():
                continue
            qid, lang, kind, q, tgt = line.rstrip("\n").split("\t")
            if kind == "typo":
                continue
            qs.append(dict(id=qid, kind=kind, q=q, src=f.stem,
                           labels=[] if tgt == "none" else sorted({t.strip().lower() for t in tgt.split("|")})))
    return qs


def main():
    import torch
    torch.set_num_threads(4)
    keys, _, _ = tol.vocabulary()
    qs = load_queries()
    embed = tol.labse()
    cache = SCRATCH / f"labse-{hashlib.sha256(chr(10).join(keys).encode()).hexdigest()[:16]}.pt"
    V = torch.load(cache) if cache.exists() else embed(keys)
    torch.save(V, cache)
    short = {q["id"]: [keys[i] for i in (V @ embed([q["q"]])[0]).topk(max(KS)).indices.tolist()] for q in qs}
    print(f"shortlists done for {len(qs)} queries", flush=True)
    del embed

    from strands_decider import infer
    from strands_decider.infer import load_engine
    avail = next(int(l.split()[1]) for l in open("/proc/meminfo") if l.startswith("MemAvailable")) / 1048576
    fp32 = avail > 14
    if not fp32:
        infer.SystemOneEngine._upcast_torso_for_cpu = lambda self: None
    print(f"MemAvailable {avail:.1f} GiB -> torso in {'fp32' if fp32 else 'bf16'}", flush=True)
    from strands_decider.schema import ChoiceQuestion
    engine = load_engine(CKPT, device="cpu")
    done = {(r["id"], r["k"]) for r in map(json.loads, open(OUT))} if OUT.exists() else set()
    total = len(qs) * len(KS)
    n = len(done)
    with open(OUT, "a") as f:
        for q in qs:
            for k in KS:
                if (q["id"], k) in done:
                    continue
                opts = short[q["id"]][:k] + [NONE]
                qn = ChoiceQuestion(instructions=QUESTION, criteria={o: "" for o in opts})
                t0 = time.perf_counter()
                ans = engine.ask(q["q"], {"op": qn}).answers["op"]
                dt = time.perf_counter() - t0
                row = dict(id=q["id"], k=k, kind=q["kind"], src=q["src"], q=q["q"], labels=q["labels"],
                           in_k=bool(set(q["labels"]) & set(short[q["id"]][:k])), pick=ans.choice,
                           conf=ans.confidence, secs=dt)
                f.write(json.dumps(row, ensure_ascii=False) + "\n"); f.flush()
                n += 1
                print(f"[{n}/{total}] k={k} {q['kind']:8} {q['q']!r} -> {ans.choice!r} {ans.confidence:.2f} ({dt:.1f}s)", flush=True)
    report()


def report():
    rows = [json.loads(l) for l in open(OUT)]
    def v(r):
        if r["pick"] == NONE:
            return "none"
        return "right" if r["pick"] in r["labels"] else "wrong"
    kinds = ("synonym", "analogy", "negative", "near")
    for scope, sel in (("ALL", lambda r: True), ("tolerance", lambda r: r["src"] == "queries"), ("holdout", lambda r: r["src"] == "holdout")):
        print(f"\n== {scope} ==")
        for k in KS:
            rk = [r for r in rows if r["k"] == k and sel(r)]
            wc = [r["conf"] for r in rk if v(r) == "wrong"]
            th = max(wc, default=0) + 1e-6
            auto = [r for r in rk if r["pick"] != NONE and r["conf"] >= th]
            print(f"k={k}: n={len(rk)} zero-wrong threshold {th:.4f}, resolves {len(auto)} (right, none wrong)")
            for kind in kinds:
                ks = [r for r in rk if r["kind"] == kind]
                if not ks:
                    continue
                c = {x: sum(v(r) == x for r in ks) for x in ("right", "none", "wrong")}
                res = sum(1 for r in auto if r["kind"] == kind)
                print(f"  {kind:9} n={len(ks):3} in_k={sum(r['in_k'] for r in ks):3} right={c['right']:3} none={c['none']:3} wrong={c['wrong']:3} resolved@th={res}")
            for t in (0.5, 0.7, 0.8, 0.9):
                a = [r for r in rk if r["pick"] != NONE and r["conf"] >= t]
                print(f"  t={t}: auto {len(a)} wrong {sum(v(r) == 'wrong' for r in a)}")
    print("\nlatency per decision (s), all runs:")
    for k in KS:
        lat = [r["secs"] for r in rows if r["k"] == k][1:]  # first call of the process is a warm-up outlier
        if lat:
            print(f"  k={k}: median {statistics.median(lat):.2f} mean {statistics.mean(lat):.2f} max {max(lat):.2f} n={len(lat)}")


if __name__ == "__main__":
    report() if len(sys.argv) > 1 and sys.argv[1] == "report" else main()
