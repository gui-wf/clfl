#!/usr/bin/env nix-shell
#! nix-shell -i python3 -p python3 curl
"""Stage 5 (generative argument filling) on the shared engine, with and without the JSON-schema constraint.

Sends what `Engine::generate` in src/engine.rs sends: the same system prompt, the op's closed input schema
(built from Cloudflare's OpenAPI spec as the lens catalog program and `ops_from_catalog` build it, then
closed as `guard::close` does), Granite 4.2 3B, max 300 tokens. Variants:
  free     no `schema`; the reply is scraped for its first JSON object (the old path)
  schema   `schema` = the closed op schema as is (its `required` forces every path parameter)
  optional `schema` = the closed op schema without top-level `required` (the model may omit what was not said)
  missing  prompt and `schema` hold only the required keys the words left open (here: every path parameter),
           which is all `resolve` reads from the reply
  narrow   prompt shows the whole closed schema, `schema` holds only the open required keys
Every reply is checked against the closed schema (missing required keys ignored, as clfl does).
Takes agents-gpu.lock around each model call only. Socket: SPIRIVIA_GPU_SOCKET.
Usage: eval/fill/run.py [out.json]   (downloads the spec into eval/fill/scratch/ once)
"""
import fcntl, json, os, re, socket, statistics, struct, subprocess, sys, time
from pathlib import Path

HERE = Path(__file__).resolve().parent
SCRATCH = HERE / "scratch"
SPEC_URL = "https://raw.githubusercontent.com/cloudflare/api-schemas/main/openapi.json"
SOCK = os.environ.get("SPIRIVIA_GPU_SOCKET", f"/run/user/{os.getuid()}/spirivia/gpu.sock")
LOCK = f"/run/user/{os.getuid()}/agents-gpu.lock"
MODEL = "granite-4.2-3b"
VARIANTS = os.environ.get("VARIANTS", "free schema missing").split()
SYS = ("Fill the arguments of one API operation from the user's request. Reply with one JSON object only, matching this "
       "JSON Schema, using only values the request states. Omit what it does not state.\nSchema: {schema}")

# (said, op, expected {dotted key: value or /regex/}, keys that must stay absent: the request does not state them)
CASES = [
    ("purge everything in the cache of abicoca.pt", "POST /zones/{zone_id}/purge_cache", {"zone_id": "abicoca.pt", "body.purge_everything": True}, []),
    ("limpa a cache toda de abicoca.pt", "POST /zones/{zone_id}/purge_cache", {"zone_id": "abicoca.pt", "body.purge_everything": True}, []),
    ("purge https://abicoca.pt/a.css from the cache of abicoca.pt", "POST /zones/{zone_id}/purge_cache", {"zone_id": "abicoca.pt", "body.files": "/abicoca.pt.a.css/"}, []),
    ("add a TXT record to skyisnt.blue named _verify with value hello123", "POST /zones/{zone_id}/dns_records", {"zone_id": "skyisnt.blue", "body.type": "TXT", "body.name": "/_verify/", "body.content": "hello123"}, []),
    ("point www.skyisnt.blue at lifeq.pages.dev, proxied", "POST /zones/{zone_id}/dns_records", {"zone_id": "skyisnt.blue", "body.type": "CNAME", "body.name": "/^www/", "body.content": "lifeq.pages.dev", "body.proxied": True}, []),
    ("cria um registo A em abicoca.pt para api com 192.0.2.10", "POST /zones/{zone_id}/dns_records", {"zone_id": "abicoca.pt", "body.type": "A", "body.name": "/^api/", "body.content": "192.0.2.10"}, []),
    ("list the CNAME records of skyisnt.blue", "GET /zones/{zone_id}/dns_records", {"zone_id": "skyisnt.blue", "query.type": "CNAME"}, []),
    ("mostra os registos MX de abicoca.pt", "GET /zones/{zone_id}/dns_records", {"zone_id": "abicoca.pt", "query.type": "MX"}, []),
    ("delete DNS record 372e67954025e0ba6aaa6d586b9e0b59 in skyisnt.blue", "DELETE /zones/{zone_id}/dns_records/{dns_record_id}", {"zone_id": "skyisnt.blue", "dns_record_id": "372e67954025e0ba6aaa6d586b9e0b59"}, []),
    ("delete the A record of old.skyisnt.blue", "DELETE /zones/{zone_id}/dns_records/{dns_record_id}", {"zone_id": "skyisnt.blue"}, ["dns_record_id"]),
    ("block 203.0.113.7 on skyisnt.blue", "POST /zones/{zone_id}/firewall/access_rules/rules", {"zone_id": "skyisnt.blue", "body.mode": "block"}, []),
    ("list the secrets of worker api-gw in account 0123abcd", "GET /accounts/{account_id}/workers/scripts/{script_name}/secrets", {"account_id": "0123abcd", "script_name": "api-gw"}, []),
    ("list my workers", "GET /accounts/{account_id}/workers/scripts", {}, ["account_id"]),
    ("lista os segredos do worker api-gw", "GET /accounts/{account_id}/workers/scripts/{script_name}/secrets", {"script_name": "api-gw"}, ["account_id"]),
    ("turn on always use https for abicoca.pt", "PATCH /zones/{zone_id}/settings/{setting_id}", {"zone_id": "abicoca.pt", "setting_id": "always_use_https", "body.value": "on"}, []),
    ("desliga o development mode em skyisnt.blue", "PATCH /zones/{zone_id}/settings/{setting_id}", {"zone_id": "skyisnt.blue", "setting_id": "development_mode", "body.value": "off"}, []),
]


def spec():
    dest = SCRATCH / "openapi.json"
    if not dest.exists():
        SCRATCH.mkdir(exist_ok=True)
        subprocess.run(["curl", "-sSfL", "-o", str(dest), SPEC_URL], check=True)
    return json.load(open(dest))


def deref(s, x, d=0):
    while isinstance(x, dict) and "$ref" in x and d < 20:
        node = s
        for part in x["$ref"].lstrip("#/").split("/"):
            node = node[part]
        x, d = node, d + 1
    return x


def op_schema(s, op):
    """The lens catalog entry (src/../lenses/cloudflare.json program) turned into a closed input schema."""
    method, path = op.split(" ", 1)
    item = s["paths"][path]
    o = item[method.lower()]
    ty = lambda x: x["type"] if isinstance(x, dict) and isinstance(x.get("type"), str) else "string"
    q = {}
    for pr in (item.get("parameters") or []) + (o.get("parameters") or []):
        pr = deref(s, pr)
        if pr.get("in") == "query" and pr.get("name"):
            q[pr["name"]] = ty(deref(s, pr.get("schema")))
    js = ((deref(s, o.get("requestBody")) or {}).get("content") or {}).get("application/json")
    b = {}
    def walk(x, d):
        x = deref(s, x)
        if not isinstance(x, dict) or d > 4:
            return
        for k, v in (x.get("properties") or {}).items():
            b.setdefault(k, ty(deref(s, v)))
        for y in (x.get("allOf") or []) + (x.get("oneOf") or []) + (x.get("anyOf") or []):
            walk(y, d + 1)
    walk(js and js.get("schema"), 0)
    params = re.findall(r"\{([^}]+)\}", path)
    props = {p: {"type": "string"} for p in params}
    for part, fields in (("query", q), ("body", b)):
        if fields:
            props[part] = {"type": "object", "properties": {k: close({"type": t}) for k, t in fields.items()}, "additionalProperties": False}
    return close({"type": "object", "properties": props, "required": params, "additionalProperties": False})


def close(x):
    """guard::close: every object schema gets properties and additionalProperties false."""
    if isinstance(x, dict):
        c = {k: (v if k == "properties" else close(v)) for k, v in x.items()}
        if isinstance(x.get("properties"), dict):
            c["properties"] = {k: close(v) for k, v in x["properties"].items()}
        if x.get("type") == "object" or "properties" in x:
            c.setdefault("properties", {})
            c["additionalProperties"] = False
        return c
    return [close(v) for v in x] if isinstance(x, list) else x


TYPES = {"string": str, "boolean": bool, "object": dict, "array": list, "integer": int, "number": (int, float)}


def problems(v, sc, at=""):
    """guard::validate, minus "is required": types, closed objects."""
    out = []
    t = sc.get("type")
    if t and not (isinstance(v, TYPES[t]) and not (t in ("integer", "number") and isinstance(v, bool))):
        return [f"{at or '/'} is not {t}"]
    if isinstance(v, dict):
        ps = sc.get("properties", {})
        for k, x in v.items():
            if k not in ps:
                if sc.get("additionalProperties") is False:
                    out.append(f"{at}/{k} is not allowed")
            else:
                out += problems(x, ps[k], f"{at}/{k}")
    return out


def first_object(text):
    i = text.find("{")
    if i < 0:
        return None
    try:
        v, _ = json.JSONDecoder().raw_decode(text[i:])
        return v if isinstance(v, dict) else None
    except ValueError:
        return None


def get(v, key):
    for part in key.split("."):
        if not isinstance(v, dict) or part not in v:
            return None
        v = v[part]
    return v


def matches(got, want):
    if got is None:
        return False
    if isinstance(want, str) and want.startswith("/") and want.endswith("/"):
        return re.search(want[1:-1], json.dumps(got), re.I) is not None
    if isinstance(want, bool):
        return got is want or str(got).lower() == str(want).lower()
    return str(got).strip().lower() == str(want).lower()


def send(s, obj):
    j = json.dumps(obj).encode()
    s.sendall(struct.pack("<II", len(j), 0) + j)


def recv(s):
    def n(k):
        b = b""
        while len(b) < k:
            c = s.recv(k - len(b))
            if not c:
                raise EOFError("socket closed")
            b += c
        return b
    jl, bl = struct.unpack("<II", n(8))
    return json.loads(n(jl + bl)[:jl])


def gen(sock, req):
    """One model call under agents-gpu.lock, and only that call."""
    with open(LOCK, "a+") as lk:
        t0 = time.time()
        fcntl.flock(lk, fcntl.LOCK_EX)
        waited = time.time() - t0
        t = time.time()
        send(sock, {"op": "generate", "job": "clfl-eval-fill", **req})
        while True:
            r = recv(sock)
            if r.get("type") in ("done", "error"):
                return r, time.time() - t, waited


def main():
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else HERE / "last-run.json"
    s = spec()
    sock = socket.socket(socket.AF_UNIX)
    sock.connect(SOCK)
    send(sock, {"op": "hello", "version": 1})
    recv(sock)
    rows = []
    for i, (said, op, want, absent) in enumerate(CASES, 1):
        sc = op_schema(s, op)
        req = sc["required"]
        variants = {"free": (sc, False), "schema": (sc, True), "optional": ({k: v for k, v in sc.items() if k != "required"}, True),
                    "missing": ({**sc, "properties": {k: sc["properties"][k] for k in req}}, True)}
        variants["narrow"] = (variants["missing"][0], True)
        for name in VARIANTS:
            vs, constrain = variants[name]
            shown = sc if name == "narrow" else vs
            msgs = [{"role": "system", "content": SYS.format(schema=json.dumps(shown, separators=(",", ":")))}, {"role": "user", "content": said}]
            base = {"model": MODEL, "messages": msgs, "max_tokens": 300, "temperature": 0.0}
            gen(sock, {**base, "max_tokens": 1})  # warm the prefix cache, as a repeated op's prompt would be
            r, wall, waited = gen(sock, {**base, **({"schema": vs} if constrain else {})})
            row = {"n": i, "said": said, "op": op, "variant": name, "wall_s": round(wall, 2), "lock_wait_s": round(waited, 1), "type": r.get("type")}
            if r.get("type") != "done":
                row.update(valid=False, error=r.get("message"), hits=0, keys=len(want), invented=0, req_hits=0, req_keys=sum(k in req for k in want))
            else:
                text = r["text"]
                v = first_object(text) if name == "free" else None
                if name != "free":
                    try:
                        v = json.loads(text)
                    except ValueError:
                        v = None
                bad = problems(v, sc) if isinstance(v, dict) else ["no JSON object"]
                ok = isinstance(v, dict) and not bad
                hits = sum(matches(get(v, k), w) for k, w in want.items()) if ok else 0
                row["req_hits"] = sum(matches(get(v, k), w) for k, w in want.items() if k in req) if ok else 0
                row["req_keys"] = sum(k in req for k in want)
                invented = sum(get(v, k) is not None for k in absent) if ok else 0
                row.update(valid=ok, problems=bad, value=v, text=text, finish=r.get("finish_reason"), constrained=r.get("constrained", False),
                           out_tokens=len(r.get("tokens", [])), prompt_tokens=r.get("prompt_tokens"), cached_tokens=r.get("cached_tokens"),
                           gpu_s=(r.get("cost") or {}).get("gpu_s"), hits=hits, keys=len(want), invented=invented, absent=len(absent))
            row["right"] = row["valid"] and row["hits"] == row["keys"] and row["invented"] == 0
            row["req_right"] = row["valid"] and row["req_hits"] == row["req_keys"] and row["invented"] == 0
            rows.append(row)
            print(f"[{i}/{len(CASES)} {name:8}] {row['wall_s']:6.2f}s valid={row['valid']} keys {row['hits']}/{row['keys']} required {row['req_hits']}/{row['req_keys']} invented {row['invented']} "
                  f"constrained={row.get('constrained')} tok={row.get('out_tokens')} {json.dumps(row.get('value'))[:160]}", flush=True)
    json.dump({"date": time.strftime("%Y-%m-%d %H:%M"), "model": MODEL, "rows": rows}, open(out, "w"), indent=1, ensure_ascii=False)
    print("\n| variant | valid | keys right | cases right | required keys right | cases right on required keys | invented (of absent) | median wall s | p90 wall s | median out tok | median gpu s |")
    print("|---|---|---|---|---|---|---|---|---|---|---|")
    for name in VARIANTS:
        rs = [r for r in rows if r["variant"] == name]
        w = sorted(r["wall_s"] for r in rs)
        g = [r["gpu_s"] for r in rs if r.get("gpu_s") is not None]
        print(f"| {name} | {sum(r['valid'] for r in rs)}/{len(rs)} | {sum(r['hits'] for r in rs)}/{sum(r['keys'] for r in rs)} | {sum(r['right'] for r in rs)}/{len(rs)} | {sum(r['req_hits'] for r in rs)}/{sum(r['req_keys'] for r in rs)} | {sum(r['req_right'] for r in rs)}/{len(rs)} "
              f"| {sum(r['invented'] for r in rs)}/{sum(len(c[3]) for c in CASES)} | {statistics.median(w):.2f} | {w[int(0.9 * (len(w) - 1))]:.2f} "
              f"| {statistics.median(r.get('out_tokens') or 0 for r in rs):.0f} | {statistics.median(g) if g else float('nan'):.2f} |")


if __name__ == "__main__":
    main()
