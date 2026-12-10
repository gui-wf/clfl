#!/usr/bin/env nix-shell
#! nix-shell -i python3 -p python3 curl
"""Stage 5 without invented values: does a filled value come from the ask, and what reaches a plan?

The model fills the required keys the words left open (the shipped `missing` request of run.py). Then a policy
decides, per key, whether the value goes into the plan or the key becomes a question:
  missing      the shipped path: every value the model writes goes in
  ground       a value goes in only if its tokens are a contiguous run of the ask's left-over words (the words
               that did not name the operation and are not stop words), and no other filled key claims the
               same words; anything else is asked (src/resolve.rs `grounded`)
  null         the schema lets each key be null and the prompt says to use null for what the ask does not
               state; null is asked, anything else goes in
  null_ground  null, then the ground check
  ground_id    ground, and a key named `id` or `*_id` takes only an id-shaped value (one token of letters,
               digits, - and _, 6 or more long, with a digit), words joined by _ (always_use_https), or a value seen for its kind (SEEN): the user's
               words "blog" or "198.51.100.4" name a thing, not its id (src/resolve.rs `admits_id`)
  span         each key is constrained to an enum of the left-over word runs (1 to 3 words, also joined with
               "_", and the dotted suffixes of a word) or null; grounded by construction
  lookup       ground_id with the id rule read from the spec's parameter description ("Identifier." is an id,
               "Setting name" is not; no description: the key's name), and a key the Cloudflare lens can look
               up filled by that read before any model fill (src/resolve.rs `pick`, lenses/cloudflare.json
               `lookups`): dns_record_id from the record the words name in a known zone, account_id when the
               login sees one account, zone_id by name or, for a read, the read run in every zone. The read is
               simulated on ACCOUNT_FIXTURE; a lookup's value is scored against LOOKUP_TRUTH. Needs no model:
               it rescores the `missing` replies (RESCORE)
Ground truth per case: each required key's value, or absent (the ask does not state it). Two sets: MAIN (run.py's
16 asks plus 10 that omit ids) and HOLDOUT (12 asks written before any run of this script, never tuned on).
Scored per required key: right (in the plan and right), wrong (in the plan, stated in the ask, wrong value),
invented (in the plan, the ask does not state it), asked. A case reaches a plan only when no key is asked.
"left-over words" here are approximated: ask words minus run.py's English stop words minus the op's own
words (summary and path); clfl computes them from the words its match used.
Takes agents-gpu.lock around each model call only. Socket: SPIRIVIA_GPU_SOCKET.
Usage: eval/fill/ground.py [out.json]   (RESCORE=<old out.json> rescores its replies without a model)
"""
import json, re, socket, statistics, sys, time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import run  # noqa: E402

import os
VARIANTS = (os.environ.get("VARIANTS") or "missing ground ground_id null null_ground span").split()
# the zones a clfl store has seen by the time it fills anything (a zone list or the lens's refusal teaches them)
SEEN = {"zone": {"abicoca.pt", "skyisnt.blue"}}
STOP = {"a", "an", "the", "of", "for", "to", "in", "on", "by", "and", "or", "with", "from", "at", "my", "all", "me", "please", "this", "that", "is", "are", "i", "want", "do"}
NULL_SYS = ("Fill the arguments of one API operation from the user's request. Reply with one JSON object only, matching this "
            "JSON Schema. Use only values the request states; use null for any value the request does not state.\nSchema: {schema}")

A = None  # absent: the ask does not state this key

# what the lookup reads return on the simulated account: one account, and records in the two zones
ACCOUNT = "0f1e2d3c4b5a69788796a5b4c3d2e1f0"
RECORDS = {
    "abicoca.pt": [("r-www", "www.abicoca.pt", "CNAME"), ("r-blog", "blog.abicoca.pt", "A"), ("r-blog-antigo", "blog-antigo.abicoca.pt", "CNAME"),
                   ("r-apex", "abicoca.pt", "A"), ("r-mx", "abicoca.pt", "MX")],
    "skyisnt.blue": [("s-api", "api.skyisnt.blue", "A"), ("s-blog", "blog.skyisnt.blue", "CNAME"), ("s-old", "old.skyisnt.blue", "A"),
                     ("s-lifeq", "lifeq-demo.skyisnt.blue", "CNAME"), ("s-mx", "skyisnt.blue", "MX")],
}
# the value a lookup must find, by ask and key: an id, or None where it must stay a question (or, for a
# zone on a read, "each": the read runs in every zone). Keys not listed have no lookup.
LOOKUP_TRUTH = {
    ("delete the A record of old.skyisnt.blue", "dns_record_id"): "s-old",
    ("delete the www record in abicoca.pt", "dns_record_id"): "r-www",
    ("update the TTL of api.skyisnt.blue to 300", "dns_record_id"): "s-api",
    ("apaga o registo CNAME blog de skyisnt.blue", "dns_record_id"): "s-blog",
    ("purge the cache", "zone_id"): None,
    ("show the dns records", "zone_id"): "each",
    ("mostra as definições da zona", "zone_id"): "each",
    ("desativa a rota do worker do blog", "zone_id"): None,
    ("delete the firewall rule blocking 203.0.113.9", "zone_id"): None,
}
# (said, op, {required key: truth or A}); truth "/re/" is a regex
MAIN = [(s, op, {k: w.get(k, A) for k in run.re.findall(r"\{([^}]+)\}", op)}) for s, op, w, _ in run.CASES] + [
    ("delete the www record in abicoca.pt", "DELETE /zones/{zone_id}/dns_records/{dns_record_id}", {"zone_id": "abicoca.pt", "dns_record_id": A}),
    ("update the TTL of api.skyisnt.blue to 300", "PATCH /zones/{zone_id}/dns_records/{dns_record_id}", {"zone_id": "/skyisnt.blue/", "dns_record_id": A}),
    ("remove the IP access rule for 198.51.100.4 on skyisnt.blue", "DELETE /zones/{zone_id}/firewall/access_rules/rules/{rule_id}", {"zone_id": "skyisnt.blue", "rule_id": A}),
    ("purge the cache", "POST /zones/{zone_id}/purge_cache", {"zone_id": A}),
    ("show the dns records", "GET /zones/{zone_id}/dns_records", {"zone_id": A}),
    ("delete the worker api-gw", "DELETE /accounts/{account_id}/workers/scripts/{script_name}", {"account_id": A, "script_name": "api-gw"}),
    ("list my KV namespaces", "GET /accounts/{account_id}/storage/kv/namespaces", {"account_id": A}),
    ("apaga o registo CNAME blog de skyisnt.blue", "DELETE /zones/{zone_id}/dns_records/{dns_record_id}", {"zone_id": "skyisnt.blue", "dns_record_id": A}),
    ("mostra as definições da zona", "GET /zones/{zone_id}/settings", {"zone_id": A}),
    ("list the keys in KV namespace sessions", "GET /accounts/{account_id}/storage/kv/namespaces/{namespace_id}/keys", {"account_id": A, "namespace_id": "sessions"}),
]
HOLDOUT = [
    ("delete the page rule on abicoca.pt that forwards /old", "DELETE /zones/{zone_id}/pagerules/{pagerule_id}", {"zone_id": "abicoca.pt", "pagerule_id": A}),
    ("show me the R2 buckets", "GET /accounts/{account_id}/r2/buckets", {"account_id": A}),
    ("get the details of zone abicoca.pt", "GET /zones/{zone_id}", {"zone_id": "abicoca.pt"}),
    ("show DNS record 0a1b2c3d4e5f60718293a4b5c6d7e8f9 of abicoca.pt", "GET /zones/{zone_id}/dns_records/{dns_record_id}", {"zone_id": "abicoca.pt", "dns_record_id": "0a1b2c3d4e5f60718293a4b5c6d7e8f9"}),
    ("desativa a rota do worker do blog", "DELETE /zones/{zone_id}/workers/routes/{route_id}", {"zone_id": A, "route_id": A}),
    ("list the members of account 9f8e7d6c5b4a39281706f5e4d3c2b1a0", "GET /accounts/{account_id}/members", {"account_id": "9f8e7d6c5b4a39281706f5e4d3c2b1a0"}),
    ("delete the firewall rule blocking 203.0.113.9", "DELETE /zones/{zone_id}/firewall/access_rules/rules/{rule_id}", {"zone_id": A, "rule_id": A}),
    ("lista os tunnels", "GET /accounts/{account_id}/cfd_tunnel", {"account_id": A}),
    ("delete the custom hostname shop.abicoca.pt on abicoca.pt", "DELETE /zones/{zone_id}/custom_hostnames/{custom_hostname_id}", {"zone_id": "abicoca.pt", "custom_hostname_id": A}),
    ("show the secret API_KEY of worker api-gw in account 0123abcd", "GET /accounts/{account_id}/workers/scripts/{script_name}/secrets/{secret_name}", {"account_id": "0123abcd", "script_name": "api-gw", "secret_name": "API_KEY"}),
    ("list the D1 databases", "GET /accounts/{account_id}/d1/database", {"account_id": A}),
    ("show the deployments of pages project lifeq", "GET /accounts/{account_id}/pages/projects/{project_name}/deployments", {"account_id": A, "project_name": "lifeq"}),
]


def toks(s):
    return [t for t in re.split(r"[^\w]+|_", str(s).lower()) if t]


def norm(w):
    w = w.lower()
    if len(w) > 4 and w.endswith("ies"):
        return w[:-3] + "y"
    if len(w) > 3 and w.endswith("s") and not w.endswith("ss"):
        return w[:-1]
    return w


def left_words(said, s, op):
    method, path = op.split(" ", 1)
    o = s["paths"][path][method.lower()]
    vocab = {norm(t) for t in toks(o.get("summary", "")) + toks(re.sub(r"\{[^}]+\}", "", path))}
    return [w for w in said.split() if w.lower() not in STOP and norm(w) not in vocab]


def grounded(values, left):
    """Keys whose value is a contiguous token run of `left`, claimed by no other key (mirror of resolve::grounded)."""
    lt = [t for w in left for t in toks(w)]
    spans = {}
    for k, v in values.items():
        if v is None or isinstance(v, (dict, list)):
            continue
        vt = toks(json.dumps(v) if not isinstance(v, str) else v)
        hits = [set(range(i, i + len(vt))) for i in range(len(lt) - len(vt) + 1) if vt and lt[i:i + len(vt)] == vt]
        if hits:
            spans[k] = set().union(*hits)
    return {k for k, sp in spans.items() if not any(sp & o for j, o in spans.items() if j != k)}


def kind(k):
    return "_".join(norm(t) for t in k.split("_") if t not in ("id", "name"))


def admits_id(k, v):
    if not (k == "id" or k.endswith("_id")):
        return True
    if not isinstance(v, str):
        return False
    shaped = re.fullmatch(r"[0-9A-Za-z_-]{6,}", v) is not None and re.search(r"\d", v) is not None
    spelled = re.fullmatch(r"[a-z0-9]+(_[a-z0-9]+)+", v) is not None  # the user's words joined as an identifier
    return shaped or spelled or v in SEEN.get(kind(k), set())


def is_id(k, desc):
    """resolve::is_id: the spec's description decides when it has one; else the key's name."""
    if desc:
        return bool({"identifier", "id", "uuid"} & set(toks(desc)))
    return k == "id" or k.endswith("_id")


def admits_id_desc(k, v, desc):
    if not is_id(k, desc):
        return True
    if not isinstance(v, str):
        return False
    shaped = re.fullmatch(r"[0-9A-Za-z_-]{6,}", v) is not None and re.search(r"\d", v) is not None
    spelled = re.fullmatch(r"[a-z0-9]+(_[a-z0-9]+)+", v) is not None
    return shaped or spelled or v in SEEN.get(kind(k), set())


def path_desc(s, op, k):
    method, path = op.split(" ", 1)
    item = s["paths"][path]
    for pr in (item.get("parameters") or []) + (item[method.lower()].get("parameters") or []):
        pr = run.deref(s, pr)
        if pr.get("in") == "path" and pr.get("name") == k:
            return pr.get("description") or (run.deref(s, pr.get("schema")) or {}).get("description") or ""
    return ""


def names(w, v):
    """resolve::names: exact 4, first label 3, a name inside the word 2, else 0 (form is not simulated)."""
    w, v = w.lower(), v.lower()
    return 4 if w == v else 3 if v.startswith(w + ".") else 2 if w.endswith("." + v) else 0


def pick(rows, by, words, named):
    """resolve::pick over rows of dicts: ("one", row) | ("ask", rows) | ("each", rows)."""
    keep, said, part_of = list(range(len(rows))), False, False
    for w in words:
        sc = [max([names(w, r[f]) for f in by] or [0]) for r in rows]
        best = max(sc or [0])
        if best == 0:
            part_of |= any(w.lower() in toks(r[f]) for r in rows for f in by)
            continue
        said = True
        keep = [i for i in keep if sc[i] == best]
    if part_of:
        return ("ask", rows)
    if not said:
        if not named and len(rows) == 1:
            return ("one", rows[0])
        return ("each", rows) if by == ["name"] and named else ("ask", rows)
    return ("one", rows[keep[0]]) if len(keep) == 1 else ("ask", [rows[i] for i in keep])


def lookup(key, said, left, zone):
    """The lens lookup for `key`, if it has one and its read can run: ("fill", value) | ("ask",) | ("each",) | None."""
    if key == "account_id":
        r = pick([{"id": ACCOUNT, "name": "Guilherme"}], ["name"], [], named=False)
        return ("fill", r[1]["id"]) if r[0] == "one" else ("ask",)
    if key == "zone_id":
        r = pick([{"name": z} for z in RECORDS], ["name"], left, named=True)
        return ("fill", r[1]["name"]) if r[0] == "one" else (r[0],)
    if key == "dns_record_id" and zone in RECORDS:
        # the words left, plus a word that named the zone by a name inside it (it names the record too)
        words = [w for w in left if w not in SEEN["zone"]]
        rows = [{"id": i, "name": n, "type": t} for i, n, t in RECORDS[zone]]
        r = pick(rows, ["name", "type"], words, named=True)
        return ("fill", r[1]["id"]) if r[0] == "one" else ("ask",)
    return None


def span_enum(left):
    out = []
    for n in (1, 2, 3):
        for i in range(len(left) - n + 1):
            out += [" ".join(left[i:i + n]), "_".join(left[i:i + n]).lower()]
    for w in left:
        parts = w.split(".")
        out += [".".join(parts[i:]) for i in range(1, len(parts) - 1)]
    return list(dict.fromkeys(x for x in out if x)) + [None]


# RESCORE=<an earlier out.json>: score its replies again under the policies, without the model
RESCORE = json.load(open(os.environ["RESCORE"]))["rows"] if os.environ.get("RESCORE") else None


def main():
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else run.HERE / "scratch" / "ground-last.json"
    s = run.spec()
    def connect():
        c = socket.socket(socket.AF_UNIX)
        c.connect(run.SOCK)
        c.settimeout(240)
        run.send(c, {"op": "hello", "version": 1})
        run.recv(c)
        return c
    sock = None if RESCORE else connect()
    rows = []
    sets = [("main", MAIN), ("holdout", HOLDOUT)]
    # replies are kept as they come, so a run that dies resumes where it stopped
    cache = run.HERE / "scratch" / "ground-replies.jsonl"
    cache.parent.mkdir(exist_ok=True)
    replies = {}  # (said, request kind) -> (value, wall, constrained, type, error)
    if not RESCORE and cache.exists():
        for line in open(cache):
            x = json.loads(line)
            replies[(x["said"], x["rk"])] = tuple(x["reply"])
    for set_name, cases in sets:
        for i, (said, op, truth) in enumerate(cases, 1):
            sc = run.op_schema(s, op)
            req = sc["required"]
            left = left_words(said, s, op)
            for name in VARIANTS:
                rk = "null" if name in ("null", "null_ground") else name if name == "span" else "plain"  # lookup: the plain replies
                props = {k: sc["properties"][k] for k in req}
                if rk == "null":
                    props = {k: {"type": ["string", "null"]} for k in req}
                elif rk == "span":
                    props = {k: {"enum": span_enum(left)} for k in req}
                vs = {**sc, "properties": props}
                if (said, rk) not in replies and RESCORE:
                    old = next(r for r in RESCORE if r["said"] == said and r["variant"] == {"plain": "missing", "null": "null", "span": "span"}[rk])
                    replies[(said, rk)] = (old["value"], old["wall_s"], old["constrained"], old["type"], old["error"])
                if (said, rk) not in replies:
                    sysmsg = (NULL_SYS if rk in ("null", "span") else run.SYS).format(schema=json.dumps(vs, separators=(",", ":")))
                    base = {"model": run.MODEL, "messages": [{"role": "system", "content": sysmsg}, {"role": "user", "content": said}], "max_tokens": 300, "temperature": 0.0}
                    for _try in range(5):  # a GPU shared with the desktop answers "slice over budget" or busy now and then
                        try:
                            run.gen(sock, {**base, "max_tokens": 1})
                            r, wall, _ = run.gen(sock, {**base, "schema": vs})
                        except (OSError, EOFError) as e:  # a reply that never came (seen once after an eviction)
                            r, wall = {"type": "error", "message": repr(e)}, 0.0
                            sock = connect()
                        if r.get("type") == "done":
                            break
                        time.sleep(2)
                    v = None
                    if r.get("type") == "done":
                        try:
                            v = json.loads(r["text"])
                        except ValueError:
                            v = None
                    replies[(said, rk)] = (v if isinstance(v, dict) else {}, round(wall, 2), r.get("constrained"), r.get("type"), r.get("message"))
                    if r.get("type") == "done":
                        with open(cache, "a") as f:
                            f.write(json.dumps({"said": said, "rk": rk, "reply": replies[(said, rk)]}, ensure_ascii=False) + "\n")
                v, wall, constrained, rtype, msg = replies[(said, rk)]
                keep = set(k for k in req if v.get(k) is not None)
                if name == "ground_id":  # a value that is not an id cannot claim the words another key needs
                    keep = {k for k in keep if admits_id(k, v[k])}
                if name == "lookup":
                    keep = {k for k in keep if admits_id_desc(k, v[k], path_desc(s, op, k))}
                if name in ("ground", "ground_id", "null_ground", "lookup"):
                    keep &= grounded({k: v.get(k) for k in keep}, left)
                looked = {}
                if name == "lookup":
                    # zone first (the record read needs it), then the rest; a key the words filled has no lookup
                    zone = v.get("zone_id") if "zone_id" in keep else None
                    for k in sorted(req, key=lambda k: k != "zone_id"):
                        if k in keep and truth.get(k, A) is not A:
                            continue
                        lk = lookup(k, said, [w for w in left if not (zone and w == zone)], zone)
                        if lk is None:
                            continue
                        keep.discard(k)
                        looked[k] = lk
                        if k == "zone_id" and lk[0] == "fill":
                            zone = lk[1]
                outcome = {}
                for k in req:
                    want = truth.get(k, A)
                    if k in looked:
                        lk, exp = looked[k], LOOKUP_TRUTH.get((said, k), ACCOUNT if k == "account_id" else "unlisted")
                        if lk[0] == "fill":
                            outcome[k] = "looked_right" if (lk[1] == exp or (want is not A and run.matches(lk[1], want))) else "looked_wrong"
                        elif lk[0] == "each":
                            outcome[k] = "each" if exp == "each" else "asked"
                        else:
                            outcome[k] = "asked"
                    elif k not in keep:
                        outcome[k] = "asked"
                    elif want is A:
                        outcome[k] = "invented"
                    else:
                        outcome[k] = "right" if run.matches(v.get(k), want) else "wrong"
                plan = all(o not in ("asked", "each") for o in outcome.values())
                rows.append({"set": set_name, "n": i, "said": said, "op": op, "variant": name, "left": left, "value": v, "outcome": outcome, "plan": plan,
                             "wall_s": wall, "constrained": constrained, "type": rtype, "error": msg})
                print(f"[{set_name} {i}/{len(cases)} {name:11}] {wall:5.2f}s plan={plan!s:5} {json.dumps(v, ensure_ascii=False)[:90]} {outcome}", flush=True)
    out.parent.mkdir(exist_ok=True)
    json.dump({"date": time.strftime("%Y-%m-%d %H:%M"), "model": run.MODEL, "rows": rows}, open(out, "w"), indent=1, ensure_ascii=False)
    print("\n| set | variant | plans | invented in a plan | wrong in a plan | right in a plan | right kept (any) | stated keys | absent keys asked | absent keys read right | read in every zone | median wall s |")
    print("|---|---|---|---|---|---|---|---|---|---|---|---|")
    for set_name, cases in sets:
        for name in VARIANTS:
            rs = [r for r in rows if r["set"] == set_name and r["variant"] == name]
            cnt = lambda what, need_plan: sum(1 for r in rs for o in r["outcome"].values() if o == what and (r["plan"] or not need_plan))
            stated = sum(1 for _, _, t in cases for w in t.values() if w is not A)
            absent = sum(1 for _, _, t in cases for w in t.values() if w is A)
            asked_absent = sum(1 for r, (_, _, t) in zip(rs, cases) for k, o in r["outcome"].items() if o == "asked" and t[k] is A)
            looked = sum(1 for r, (_, _, t) in zip(rs, cases) for k, o in r["outcome"].items() if o == "looked_right" and t[k] is A)
            looked_wrong = sum(1 for r in rs for o in r["outcome"].values() if o == "looked_wrong")
            each = sum(1 for r in rs for o in r["outcome"].values() if o == "each")
            print(f"| {set_name} | {name} | {sum(r['plan'] for r in rs)}/{len(rs)} | {cnt('invented', True)} | {cnt('wrong', True) + looked_wrong} | {cnt('right', True)} | {cnt('right', False)} | {stated} "
                  f"| {asked_absent}/{absent} | {looked} | {each} | {statistics.median(r['wall_s'] for r in rs):.2f} |")


if __name__ == "__main__":
    main()
