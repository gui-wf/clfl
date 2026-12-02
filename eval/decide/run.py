"""Decision-model eval: does Strands Decider 2B pick the right op from LaBSE's top-5, with usable confidence?

Run through eval/decide/run.sh. Reuses vocabulary, queries and the LaBSE embedder of eval/tolerance/run.py.
Writes eval/decide/scratch/decisions.jsonl (resumable) and prints the tables RESULTS.md quotes.
"""
import importlib.util, json, statistics, sys, time
from pathlib import Path

HERE = Path(__file__).resolve().parent
SCRATCH = HERE / "scratch"
CKPT = "StrandsAgents/strands-decider-2B-hobson-v19"
NONE = "none of these"
QUESTION = ("The user asked for something in the Cloudflare API. Which listed Cloudflare API term "
            "or operation does the request mean? Pick 'none of these' if no option is what they mean.")

spec = importlib.util.spec_from_file_location("tol", HERE.parent / "tolerance" / "run.py")
tol = importlib.util.module_from_spec(spec)
spec.loader.exec_module(tol)
tol.SCRATCH = SCRATCH


def main():
    import torch
    torch.set_num_threads(4)
    keys, kinds, _ = tol.vocabulary()
    qs = tol.queries()
    embed = tol.labse()
    import hashlib
    cache = SCRATCH / f"labse-{hashlib.sha256(chr(10).join(keys).encode()).hexdigest()[:16]}.pt"
    V = torch.load(cache) if cache.exists() else embed(keys)
    torch.save(V, cache)
    shortlists = {}
    for q in qs:
        sims = V @ embed([q["q"]])[0]
        shortlists[q["id"]] = [keys[i] for i in sims.topk(5).indices.tolist()]
    print(f"shortlists done for {len(qs)} queries", flush=True)
    del embed

    from strands_decider import infer
    from strands_decider.infer import load_engine
    avail = next(int(l.split()[1]) for l in open("/proc/meminfo") if l.startswith("MemAvailable")) / 1048576
    fp32 = avail > 14  # fp32 torso needs ~9 GB; bf16 ~4.5 GB and is slower on CPU
    if not fp32:
        infer.SystemOneEngine._upcast_torso_for_cpu = lambda self: None
    print(f"MemAvailable {avail:.1f} GiB -> torso in {'fp32' if fp32 else 'bf16'}", flush=True)
    from strands_decider.schema import ChoiceQuestion
    t0 = time.perf_counter()
    engine = load_engine(CKPT, device="cpu")
    print(f"model loaded in {time.perf_counter() - t0:.0f}s", flush=True)

    out = SCRATCH / "decisions.jsonl"
    done = {json.loads(l)["id"] for l in open(out)} if out.exists() else set()
    with open(out, "a") as f:
        for n, q in enumerate(qs):
            if q["id"] in done:
                continue
            opts = shortlists[q["id"]] + [NONE]
            qn = ChoiceQuestion(instructions=QUESTION, criteria={o: "" for o in opts})
            t0 = time.perf_counter()
            ans = engine.ask(q["q"], {"op": qn}).answers["op"]
            dt = time.perf_counter() - t0
            row = dict(id=q["id"], kind=q["kind"], q=q["q"], labels=sorted(q["labels"]), shortlist=shortlists[q["id"]],
                       pick=ans.choice, conf=ans.confidence, probs=ans.probabilities, secs=dt)
            f.write(json.dumps(row, ensure_ascii=False) + "\n"); f.flush()
            print(f"[{n + 1}/{len(qs)}] {q['kind']:9} {q['q']!r} -> {ans.choice!r} conf {ans.confidence:.2f} ({dt:.1f}s)", flush=True)
    report([json.loads(l) for l in open(out)])


def report(rows):
    lab = lambda r: set(r["labels"])
    def verdict(r):  # right / abstain / wrong
        if r["pick"] == NONE:
            return "abstain"
        return "right" if r["pick"] in lab(r) else "wrong"
    kinds = sorted({r["kind"] for r in rows})
    print("\nkind  n  in_top5  top1_right  abstain  wrong  neg_none")
    for k in kinds:
        ks = [r for r in rows if r["kind"] == k]
        in5 = sum(bool(lab(r) & set(r["shortlist"])) for r in ks)
        c = {v: sum(verdict(r) == v for r in ks) for v in ("right", "abstain", "wrong")}
        print(f"{k:9} {len(ks):3} {in5:3} {c['right']:3} {c['abstain']:3} {c['wrong']:3}")
    pos = [r for r in rows if r["kind"] in ("synonym", "analogy", "typo")]
    allr = rows
    # zero-wrong threshold: auto-pick = pick != none and conf >= t; wrong = pick not in labels (negatives: any pick)
    wrong_conf = [r["conf"] for r in allr if r["pick"] != NONE and r["pick"] not in lab(r)]
    s = max(wrong_conf, default=0) + 1e-6
    print(f"\nzero-wrong threshold on pick confidence: {s:.4f}")
    for k in kinds:
        ks = [r for r in rows if r["kind"] == k]
        res = sum(1 for r in ks if r["pick"] != NONE and r["conf"] >= s and r["pick"] in lab(r))
        print(f"  {k:9} auto-resolved right at that threshold: {res}/{len(ks)}")
    for t in (0.5, 0.7, 0.8, 0.9, 0.95):
        auto = [r for r in allr if r["pick"] != NONE and r["conf"] >= t]
        print(f"  t={t}: auto {len(auto)}, wrong {sum(r['pick'] not in lab(r) for r in auto)}")
    lat = [r["secs"] for r in rows]
    print(f"latency s per decision: median {statistics.median(lat):.2f} max {max(lat):.2f}")
    print("wrong picks:")
    for r in allr:
        if verdict(r) == "wrong":
            print(f"  {r['kind']:9} {r['q']!r} -> {r['pick']!r} conf {r['conf']:.2f} labels {r['labels']}")


if __name__ == "__main__":
    if len(sys.argv) > 1 and sys.argv[1] == "report":
        report([json.loads(l) for l in open(SCRATCH / "decisions.jsonl")])
    else:
        main()
