"""Ways to cash the decider's missed recall: option descriptions, Granite 3B query rewriting, and their mix.

Run through `eval/decide/run.sh xp rewrite` (Granite rewrites through spirivia-gpud, cached), then
`eval/decide/run.sh xp` (decider over every variant, resumable), then `eval/decide/run.sh xp report`.
Hold /run/user/1000/agents-gpu.lock around both model steps. Queries and scoring as run_k.py.
"""
import hashlib, importlib.util, json, os, socket, statistics, struct, sys, time
from pathlib import Path

HERE = Path(__file__).resolve().parent
SCRATCH = HERE / "scratch"
OUT = SCRATCH / "decisions-xp.jsonl"
REWRITES = SCRATCH / "rewrites.json"  # prompt 1: may answer none (108 of 148 did, 59 of 94 answerable)
REWRITES2 = SCRATCH / "rewrites2.json"  # prompt 2: always rewrites; the shortlist source for rw variants

spec = importlib.util.spec_from_file_location("rk", HERE / "run_k.py")
rk = importlib.util.module_from_spec(spec)
spec.loader.exec_module(rk)
tol, NONE, QUESTION, CKPT = rk.tol, rk.NONE, rk.QUESTION, rk.CKPT

# Few-shot examples are written to avoid every label in queries.tsv and holdout.tsv.
REWRITE_SYS = (
    "You map a request to the Cloudflare API operation it means. Answer with one short operation summary "
    "in English, in Cloudflare's own words (verb + Cloudflare noun), nothing else. If the request is not "
    "about something the Cloudflare API manages, answer: none")
REWRITE_SYS2 = (
    "You map a request to the Cloudflare API operation it most likely means. Answer with one short operation "
    "summary in English, in Cloudflare's own words (verb + Cloudflare noun), nothing else.")
SHOTS2 = [("show my spectrum apps", "List Spectrum applications"),
          ("apaga a regra de limite de pedidos", "Delete a rate limit"),
          ("kick the stale origin certificate", "Revoke Origin CA certificate")]
SHOTS = [("show my spectrum apps", "List Spectrum applications"),
         ("apaga a regra de limite de pedidos", "Delete a rate limit"),
         ("o tempo em lisboa amanhã", "none"),
         ("kick the stale origin certificate", "Revoke Origin CA certificate")]

# variant: (shortlist source, k, descriptions?)
VARIANTS = {
    "base5": ("q", 5, False),
    "desc5": ("q", 5, True),
    "rw5": ("rw", 5, False),
    "rwdesc5": ("rw", 5, True),
    "union": ("union", 5, False),
    "uniondesc": ("union", 5, True),
    "desc10": ("q", 10, True),
    # the rewrite also goes into the state the decider reads
    "rwstate5": ("q", 5, False, True),
    "unionstate": ("union", 5, False, True),
}


def gpud_generate(s, msgs):
    def send(j):
        b = json.dumps(j).encode(); s.sendall(struct.pack("<II", len(b), 0) + b)
    def recv():
        h = b""
        while len(h) < 8:
            h += s.recv(8 - len(h))
        jl, bl = struct.unpack("<II", h); d = b""
        while len(d) < jl + bl:
            d += s.recv(jl + bl - len(d))
        return json.loads(d[:jl])
    send({"op": "generate", "job": "clfl-rw", "model": "granite-4.2-3b", "messages": msgs,
          "max_tokens": 24, "temperature": 0, "stop": ["\n"]})
    while True:
        r = recv()
        if r.get("type") == "part":
            continue
        if r.get("type") != "done":
            raise RuntimeError(r)
        return r["text"].strip().strip('."\''), r["cost"]


def rewrite(v2=False):
    qs = rk.load_queries()
    dest, sysp, shots = (REWRITES2, REWRITE_SYS2, SHOTS2) if v2 else (REWRITES, REWRITE_SYS, SHOTS)
    have = json.load(open(dest)) if dest.exists() else {}
    s = socket.socket(socket.AF_UNIX); s.connect(os.environ["XDG_RUNTIME_DIR"] + "/spirivia/gpu.sock")
    b = json.dumps({"op": "hello", "version": 1}).encode(); s.sendall(struct.pack("<II", len(b), 0) + b)
    s.recv(65536)
    for i, q in enumerate(qs):
        if q["q"] in have:
            continue
        msgs = [{"role": "system", "content": sysp}]
        for u, a in shots:
            msgs += [{"role": "user", "content": u}, {"role": "assistant", "content": a}]
        msgs.append({"role": "user", "content": q["q"]})
        t0 = time.perf_counter()
        for _ in range(30):
            try:
                text, cost = gpud_generate(s, msgs); break
            except RuntimeError as e:  # busy: the desktop holds the GPU's time budget; wait as told
                if e.args[0].get("kind") != "busy":
                    raise
                time.sleep(e.args[0].get("retry_after_s", 2))
        have[q["q"]] = dict(text=text, secs=time.perf_counter() - t0, gpu_s=cost.get("gpu_s"))
        json.dump(have, open(dest, "w"), ensure_ascii=False, indent=0)
        print(f"[{i + 1}/{len(qs)}] {q['kind']:8} {q['q']!r} -> {text!r} ({have[q['q']]['secs']:.1f}s)", flush=True)


PICK_SYS = ("A user asked for something in the Cloudflare API. Below are numbered options. Answer with the number "
            "of the option the request means, or 0 if none of them is what they mean. Answer with the number only.")


def granite_pick(k=10, src="union"):
    """Granite 3B as the decider: pick a number among the described shortlist. Rows go to OUT as variant gp<k>."""
    keys, kinds, _ = tol.vocabulary()
    desc = descriptions(keys, kinds)
    short = json.load(open(SCRATCH / "shortlists-xp.json"))
    rws, rws2 = json.load(open(REWRITES)), json.load(open(REWRITES2))
    v = f"gp{k}{'' if src == 'union' else src}"
    done = {(r["id"], r["v"]) for r in map(json.loads, open(OUT))} if OUT.exists() else set()
    s = socket.socket(socket.AF_UNIX); s.connect(os.environ["XDG_RUNTIME_DIR"] + "/spirivia/gpu.sock")
    b = json.dumps({"op": "hello", "version": 1}).encode(); s.sendall(struct.pack("<II", len(b), 0) + b); s.recv(65536)
    with open(OUT, "a") as f:
        for q in rk.load_queries():
            if (q["id"], v) in done:
                continue
            sl = short[q["id"]][src][:k]
            lst = "\n".join(f"{i + 1}. {o} - {desc.get(o, '')}" for i, o in enumerate(sl))
            msgs = [{"role": "system", "content": PICK_SYS},
                    {"role": "user", "content": f"Request: {q['q']}\n\nOptions:\n0. none of these\n{lst}"}]
            t0 = time.perf_counter()
            for _ in range(30):
                try:
                    text, _c = gpud_generate(s, msgs); break
                except RuntimeError as e:
                    if e.args[0].get("kind") != "busy":
                        raise
                    time.sleep(e.args[0].get("retry_after_s", 2))
            num = "".join(ch for ch in text.split()[0] if ch.isdigit()) if text.split() else ""
            pick = sl[int(num) - 1] if num and 0 < int(num) <= len(sl) else NONE
            row = dict(id=q["id"], v=v, kind=q["kind"], src=q["src"], q=q["q"], labels=q["labels"], shortlist=sl,
                       in_k=bool(set(q["labels"]) & set(sl)), pick=pick, conf=0.0, raw=text,
                       rw=rws[q["q"]]["text"], rw2=rws2[q["q"]]["text"], secs=time.perf_counter() - t0)
            f.write(json.dumps(row, ensure_ascii=False) + "\n"); f.flush()
            print(f"{v} {q['kind']:8} {q['q']!r} -> {text!r} = {pick!r}", flush=True)


def gpud_embed_recall():
    """Recall@5/10 of ask vs ask+rewrite fusion with the embedder clfl actually calls (gpud embed_text)."""
    import array
    keys, _, _ = tol.vocabulary()
    rws2 = json.load(open(REWRITES2))
    qs = [q for q in rk.load_queries() if q["kind"] in ("synonym", "analogy")]
    s = socket.socket(socket.AF_UNIX); s.connect(os.environ["XDG_RUNTIME_DIR"] + "/spirivia/gpu.sock")
    def send(j):
        b = json.dumps(j).encode(); s.sendall(struct.pack("<II", len(b), 0) + b)
    def recv():
        h = b""
        while len(h) < 8:
            h += s.recv(8 - len(h))
        jl, bl = struct.unpack("<II", h); d = b""
        while len(d) < jl + bl:
            d += s.recv(jl + bl - len(d))
        return json.loads(d[:jl]), d[jl:]
    send({"op": "hello", "version": 1}); recv()
    def emb(texts):
        out = []
        for i in range(0, len(texts), 256):
            chunk = texts[i:i + 256]
            while True:
                send({"op": "embed_text", "job": "clfl-xp", "texts": chunk})
                while True:
                    j, b = recv()
                    if j.get("type") != "part":
                        break
                if j.get("type") == "done":
                    break
                if j.get("kind") != "busy":
                    raise RuntimeError(j)
                time.sleep(j.get("retry_after_s", 2))
            a = array.array("f"); a.frombytes(b)
            d = len(a) // len(chunk)
            out += [a[k * d:(k + 1) * d] for k in range(len(chunk))]
        return out
    import torch
    V = torch.nn.functional.normalize(torch.tensor([list(x) for x in emb(keys)]), dim=-1)
    Q = torch.nn.functional.normalize(torch.tensor([list(x) for x in emb([q["q"] for q in qs] + [rws2[q["q"]]["text"] for q in qs])]), dim=-1)
    n = len(qs)
    for name in ("ask", "fused"):
        res = {}
        for i, q in enumerate(qs):
            a = (V @ Q[i]).argsort(descending=True)[:60].tolist()
            if name == "ask":
                order = a
            else:
                b = (V @ Q[n + i]).argsort(descending=True)[:60].tolist()
                sc = {}
                for lst in (a, b):
                    for r, x in enumerate(lst):
                        sc[x] = sc.get(x, 0) + 1 / (60 + r)
                order = sorted(sc, key=lambda x: -sc[x])
            for K in (5, 10):
                hit = bool(set(q["labels"]) & {keys[x] for x in order[:K]})
                key = (q["src"], q["kind"], K)
                res[key] = res.get(key, 0) + hit
        print(name, {f"{s_}/{k_[:3]}@{K}": v for (s_, k_, K), v in sorted(res.items())}, flush=True)


def descriptions(keys, kinds):
    """One line per vocabulary string, from the spec: what it is and where it lives."""
    spec_ = json.load(open(tol.SCRATCH / "openapi.json"))
    seg_eg, summ, tag_n, grp_n = {}, {}, {}, {}
    for path, item in spec_["paths"].items():
        for seg in path.split("/"):
            if seg and not seg.startswith("{"):
                seg_eg.setdefault(seg.lower(), path)
        for meth, op in item.items():
            if not isinstance(op, dict):
                continue
            tags = op.get("tags", [])
            if op.get("summary"):
                summ.setdefault(op["summary"].strip().lower(), f"{meth.upper()} {path}" + (f" ({tags[0]})" if tags else ""))
            for t in tags:
                tag_n[t.strip().lower()] = tag_n.get(t.strip().lower(), 0) + 1
            for g in op.get("x-api-token-group") or []:
                grp_n.setdefault(g.strip().lower(), f"{meth.upper()} {path}")
    out = {}
    for k, kind in zip(keys, kinds):
        if kind == "summary":
            out[k] = "operation: " + summ.get(k, "")
        elif kind == "tag":
            out[k] = f"product area with {tag_n.get(k, 0)} operations"
        elif kind == "segment":
            out[k] = "URL path part, as in " + seg_eg.get(k, "")
        elif kind == "group":
            out[k] = "API token permission, needed by e.g. " + grp_n.get(k, "")
        else:
            out[k] = "OAuth scope"
    return out


def shortlists(qs, rws2, keys):
    import torch
    torch.set_num_threads(4)
    embed = tol.labse()
    cache = SCRATCH / f"labse-{hashlib.sha256(chr(10).join(keys).encode()).hexdigest()[:16]}.pt"
    V = torch.load(cache) if cache.exists() else embed(keys)
    torch.save(V, cache)
    top = lambda text, k: [keys[i] for i in (V @ embed([text])[0]).topk(k).indices.tolist()]
    out = {}
    for q in qs:
        rw = rws2[q["q"]]["text"]
        a = top(q["q"], 20)
        b = top(rw, 20) if rw.lower() != "none" else []
        rrf = {}
        for lst in (a, b):
            for r, x in enumerate(lst):
                rrf[x] = rrf.get(x, 0) + 1 / (60 + r)
        out[q["id"]] = dict(q=a, rw=b or a, union=sorted(rrf, key=lambda x: -rrf[x]), rw_none=not b)
    return out


def main():
    keys, kinds, _ = tol.vocabulary()
    desc = descriptions(keys, kinds)
    qs = rk.load_queries()
    rws = json.load(open(REWRITES))
    rws2 = json.load(open(REWRITES2))
    short = shortlists(qs, rws2, keys)
    json.dump(short, open(SCRATCH / "shortlists-xp.json", "w"))
    from strands_decider import infer
    from strands_decider.infer import load_engine
    from strands_decider.schema import ChoiceQuestion
    avail = next(int(l.split()[1]) for l in open("/proc/meminfo") if l.startswith("MemAvailable")) / 1048576
    if avail <= 14:
        infer.SystemOneEngine._upcast_torso_for_cpu = lambda self: None
    print(f"MemAvailable {avail:.1f} GiB -> torso in {'fp32' if avail > 14 else 'bf16'}", flush=True)
    engine = load_engine(CKPT, device="cpu")
    done = {(r["id"], r["v"]) for r in map(json.loads, open(OUT))} if OUT.exists() else set()
    want = [v for v in (sys.argv[1:] or VARIANTS)]
    total, n = len(qs) * len(want), sum(1 for d in done if d[1] in want)
    with open(OUT, "a") as f:
        for v in want:
            src, k, usedesc, *st = VARIANTS[v]
            for q in qs:
                if (q["id"], v) in done:
                    continue
                sl = short[q["id"]][src][:k]
                crit = {o: (desc.get(o, "") if usedesc else "") for o in sl}
                crit[NONE] = "the request is not about any listed option" if usedesc else ""
                t0 = time.perf_counter()
                state = f'{q["q"]}\n(it likely means: {rws2[q["q"]]["text"]})' if st else q["q"]
                ans = engine.ask(state, {"op": ChoiceQuestion(instructions=QUESTION, criteria=crit)}).answers["op"]
                dt = time.perf_counter() - t0
                row = dict(id=q["id"], v=v, kind=q["kind"], src=q["src"], q=q["q"], labels=q["labels"], shortlist=sl,
                           in_k=bool(set(q["labels"]) & set(sl)), pick=ans.choice, conf=ans.confidence,
                           rw=rws[q["q"]]["text"], rw2=rws2[q["q"]]["text"], secs=dt)
                f.write(json.dumps(row, ensure_ascii=False) + "\n"); f.flush()
                n += 1
                print(f"[{n}/{total}] {v} {q['kind']:8} {q['q']!r} -> {ans.choice!r} {ans.confidence:.2f} ({dt:.1f}s)", flush=True)


def verdict(r, pick=None, conf=None):
    pick = r["pick"] if pick is None else pick
    if pick == NONE:
        return "none"
    return "right" if pick in r["labels"] else "wrong"


def summarize(name, rows, th=0.90):
    """End-to-end: right pick on answerable, none on negative/near. Auto at th: pick != none and conf >= th."""
    out = {}
    for scope, sel in (("holdout", "holdout"), ("main", "queries")):
        rs = [r for r in rows if r["src"] == sel]
        c = lambda kind, x: sum(1 for r in rs if r["kind"] == kind and verdict(r) == x)
        ok = c("synonym", "right") + c("analogy", "right") + c("negative", "none") + c("near", "none")
        auto = [r for r in rs if r["pick"] != NONE and r["conf"] >= th]
        wc = [r["conf"] for r in rs if verdict(r) == "wrong"]
        out[scope] = dict(n=len(rs), e2e=ok, syn=c("synonym", "right"), ana=c("analogy", "right"),
                          neg=c("negative", "none"), near=c("near", "none"), inK=sum(r["in_k"] for r in rs if r["kind"] in ("synonym", "analogy")),
                          auto=len(auto), auto_wrong=sum(verdict(r) == "wrong" for r in auto),
                          auto_right=sum(verdict(r) == "right" for r in auto), zw=max(wc, default=0))
    h, m = out["holdout"], out["main"]
    print(f"{name:22} | holdout e2e {h['e2e']:2}/{h['n']} syn {h['syn']:2}/12 ana {h['ana']}/8 neg {h['neg']}/4 near {h['near']}/4 inK {h['inK']:2} auto@{th} {h['auto_right']}r/{h['auto_wrong']}w "
          f"| main e2e {m['e2e']:3}/{m['n']} syn {m['syn']:2}/50 ana {m['ana']:2}/24 neg {m['neg']:2}/30 near {m['near']:2}/16 inK {m['inK']:2} auto@{th} {m['auto_right']}r/{m['auto_wrong']}w "
          f"| max wrong conf {max(h['zw'], m['zw']):.3f}")
    return out


def report():
    rows = [json.loads(l) for l in open(OUT)]
    by = {}
    for r in rows:
        by.setdefault(r["v"], {})[r["id"]] = r
    for v in list(VARIANTS) + sorted(x for x in by if x.startswith("gp")):
        if v in by:
            summarize(v, list(by[v].values()))
    # Post-hoc combinations over the rows already decided (no new model calls).
    def combo(name, pickfn):
        if not all(v in by for v in ("base5", "desc5", "rwdesc5", "uniondesc", "desc10")):
            return
        rs = []
        for qid, r in by["base5"].items():
            p, c = pickfn(qid)
            rs.append(dict(r, pick=p, conf=c))
        summarize(name, rs)
    def gate(v):  # the rewrite saying none is a second abstain signal
        return lambda q: (NONE, 1.0) if by[v][q]["rw"].lower() == "none" else (by[v][q]["pick"], by[v][q]["conf"])
    combo("desc5+rwnone", gate("desc5"))
    combo("uniondesc+rwnone", gate("uniondesc"))
    combo("rwdesc5+rwnone", gate("rwdesc5"))
    def agree(q):  # two shortlists agree: keep the pick; disagree: the higher-confidence one, capped below auto
        a, b = by["desc5"][q], by["rwdesc5"][q]
        if a["pick"] == b["pick"]:
            return a["pick"], max(a["conf"], b["conf"])
        w = a if a["conf"] >= b["conf"] else b
        return w["pick"], min(w["conf"], 0.89)
    combo("agree(desc5,rwdesc5)", agree)
    lat = {v: [r["secs"] for r in by[v].values()] for v in by}
    print("latency median s:", {v: round(statistics.median(x), 2) for v, x in lat.items()})
    rw = json.load(open(REWRITES))
    print("rewrite latency median s:", round(statistics.median(x["secs"] for x in rw.values()), 2))


if __name__ == "__main__":
    a = sys.argv[1:]
    if a[:1] == ["rewrite"]:
        rewrite(v2=a[1:] == ["2"])
    elif a[:1] == ["gpick"]:
        granite_pick(int(a[1]) if len(a) > 1 else 10, a[2] if len(a) > 2 else "union")
    elif a[:1] == ["gembed"]:
        gpud_embed_recall()
    elif a[:1] == ["report"]:
        report()
    else:
        main()
