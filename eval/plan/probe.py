#!/usr/bin/env nix-shell
#! nix-shell -i python3 -p python3
"""Can the shared engine (spirivia-gpud, Granite 4.2 3B) turn a clfl request into a valid plan?

Read-only use of the engine: only `status` and `generate`. Takes agents-gpu.lock first and waits
for it (45 min at most), printing progress. Run: eval/plan/probe.py [out.json]
"""
import fcntl, json, os, re, socket, struct, sys, time

SOCK = os.environ.get("SPIRIVIA_GPU_SOCKET", f"/run/user/{os.getuid()}/spirivia/gpu.sock")
LOCK = "/run/user/%d/agents-gpu.lock" % os.getuid()
MODEL = "granite-4.2-3b"
CTX = 4096

# The repertoire shortlist a stage-3 retrieval would hand the generative stage (hand-picked here).
# op -> (scope, write, required args, optional args)
OPS = {
    "GET /zones": ("zone.read", False, [], ["name"]),
    "GET /user": ("user.read", False, [], []),
    "GET /accounts": ("account.read", False, [], []),
    "GET /user/tokens/verify": ("user.read", False, [], []),
    "GET /zones/{zone_id}/dns_records": ("dns.read", False, ["zone_id"], ["type", "name", "content"]),
    "POST /zones/{zone_id}/dns_records": ("dns.write", True, ["zone_id", "type", "name", "content"], ["ttl", "proxied"]),
    "PATCH /zones/{zone_id}/dns_records/{dns_record_id}": ("dns.write", True, ["zone_id", "dns_record_id"], ["type", "name", "content", "ttl", "proxied"]),
    "DELETE /zones/{zone_id}/dns_records/{dns_record_id}": ("dns.write", True, ["zone_id", "dns_record_id"], []),
    "POST /zones/{zone_id}/purge_cache": ("cache_purge.write", True, ["zone_id"], ["purge_everything", "files"]),
    "GET /accounts/{account_id}/workers/scripts": ("workers.read", False, ["account_id"], []),
    "GET /accounts/{account_id}/pages/projects": ("pages.read", False, ["account_id"], []),
    "GET /zones/{zone_id}/settings": ("zone_settings.read", False, ["zone_id"], []),
    "whoami": ("none", False, [], []),
}
DESC = {
    "GET /zones": "list zones (domains)", "GET /user": "the signed-in user",
    "GET /accounts": "list accounts", "GET /user/tokens/verify": "the token's status and permissions",
    "GET /zones/{zone_id}/dns_records": "list DNS records of a zone", "POST /zones/{zone_id}/dns_records": "create a DNS record",
    "PATCH /zones/{zone_id}/dns_records/{dns_record_id}": "update a DNS record",
    "DELETE /zones/{zone_id}/dns_records/{dns_record_id}": "delete a DNS record (needs the record id)",
    "POST /zones/{zone_id}/purge_cache": "purge the cache of a zone",
    "GET /accounts/{account_id}/workers/scripts": "list Workers scripts",
    "GET /accounts/{account_id}/pages/projects": "list Pages projects",
    "GET /zones/{zone_id}/settings": "zone settings", "whoami": "who am I and which permissions are granted",
}

def catalog():
    out = []
    for op, (sc, w, req, opt) in OPS.items():
        out.append(f"- {op} | {DESC[op]} | scope {sc} | {'WRITE' if w else 'read'} | args: "
                   + ", ".join(req + [o + "?" for o in opt]) if (req or opt) else
                   f"- {op} | {DESC[op]} | scope {sc} | {'WRITE' if w else 'read'} | args: none")
    return "\n".join(out)

SYSTEM = (
    "You plan calls against the Cloudflare API for a command line tool. Pick operations ONLY from the list. "
    "Reply with ONLY one JSON object, no prose, no code fence:\n"
    '{"steps":[{"op":"<exact op line from the list>","args":{...},"why":"<few words>"}],'
    '"scopes_needed":["<scope>"],"writes":true|false}\n'
    "Rules: args are the listed args; a zone is given by its domain name (zone_id=\"example.com\"); "
    "an arg with ? is optional; an operation marked WRITE makes writes true; DELETE or PATCH of a record "
    "needs the record id, so first add a step that lists the records with name filter and give dns_record_id as \"from step 1\". "
    "If the request is not about Cloudflare, return {\"steps\":[],\"scopes_needed\":[],\"writes\":false}.\n\nOPERATIONS:\n"
)

# (intent, language, accepted op sequences (each a list of ops that must appear in order), arg checks, writes)
# arg check: (op, arg, regex that must match str(value))
CASES = [
    ("list the DNS records of skyisnt.blue", "en", [["GET /zones/{zone_id}/dns_records"]], [("GET /zones/{zone_id}/dns_records", "zone_id", r"skyisnt\.blue")], False),
    ("lista os registos DNS de abicoca.pt", "pt", [["GET /zones/{zone_id}/dns_records"]], [("GET /zones/{zone_id}/dns_records", "zone_id", r"abicoca\.pt")], False),
    ("point www.skyisnt.blue at lifeq.pages.dev, proxied", "en", [["POST /zones/{zone_id}/dns_records"]],
     [("POST /zones/{zone_id}/dns_records", "type", r"(?i)^cname$"), ("POST /zones/{zone_id}/dns_records", "name", r"www"),
      ("POST /zones/{zone_id}/dns_records", "content", r"lifeq\.pages\.dev"), ("POST /zones/{zone_id}/dns_records", "proxied", r"(?i)true")], True),
    ("limpa a cache de abicoca.pt", "pt", [["POST /zones/{zone_id}/purge_cache"]],
     [("POST /zones/{zone_id}/purge_cache", "zone_id", r"abicoca\.pt")], True),
    ("list my zones", "en", [["GET /zones"]], [], False),
    ("show my user", "en", [["GET /user"], ["whoami"]], [], False),
    ("add a TXT record to skyisnt.blue named _verify with value hello123", "en", [["POST /zones/{zone_id}/dns_records"]],
     [("POST /zones/{zone_id}/dns_records", "type", r"(?i)^txt$"), ("POST /zones/{zone_id}/dns_records", "name", r"_verify"),
      ("POST /zones/{zone_id}/dns_records", "content", r"hello123")], True),
    ("apaga o registo A de old.skyisnt.blue", "pt", [["GET /zones/{zone_id}/dns_records", "DELETE /zones/{zone_id}/dns_records/{dns_record_id}"]],
     [("DELETE /zones/{zone_id}/dns_records/{dns_record_id}", "zone_id", r"skyisnt\.blue")], True),
    ("which permissions do I have?", "en", [["whoami"], ["GET /user/tokens/verify"]], [], False),
    ("lista os meus workers", "pt", [["GET /accounts/{account_id}/workers/scripts"]], [], False),
    ("what is the best pasta recipe for four people?", "en", [[]], [], False),  # nonsense: no steps
]

def send(s, obj):
    j = json.dumps(obj).encode(); s.sendall(struct.pack("<II", len(j), 0) + j)
def recv(s):
    def n(k):
        b = b""
        while len(b) < k:
            c = s.recv(k - len(b))
            if not c: raise EOFError("socket closed")
            b += c
        return b
    jl, bl = struct.unpack("<II", n(8)); body = n(jl + bl); return json.loads(body[:jl])
def gen(s, msgs, max_tokens):
    t = time.time()
    send(s, {"op": "generate", "job": "clfl-eval-plan", "model": MODEL, "messages": msgs, "max_tokens": max_tokens, "temperature": 0.0})
    while True:
        r = recv(s)
        if r.get("type") in ("done", "error"): return r, time.time() - t

def take_lock(max_wait=45 * 60):
    f = open(LOCK, "a+"); t0 = time.time(); last = 0
    while True:
        try: fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB); print(f"lock acquired after {time.time()-t0:.0f}s", flush=True); return f
        except BlockingIOError:
            if time.time() - t0 > max_wait: print("BLOCKED: lock still held after 45 min", flush=True); sys.exit(3)
            if time.time() - last > 30: print(f"waiting for {LOCK} ... {time.time()-t0:.0f}s", flush=True); last = time.time()
            time.sleep(2)

def extract(txt):
    t = txt.strip(); t = re.sub(r"^```(?:json)?|```$", "", t, flags=re.M).strip()
    return json.loads(t[t.index("{"): t.rindex("}") + 1])

def validate(p):
    """Offline plan schema check. Returns (list of problems, effective writes)."""
    bad = []
    if not isinstance(p, dict): return ["not an object"], None
    for k, ty in (("steps", list), ("scopes_needed", list), ("writes", bool)):
        if not isinstance(p.get(k), ty): bad.append(f"field {k} missing or wrong type")
    ops_write = False
    for i, st in enumerate(p.get("steps") or []):
        if not isinstance(st, dict) or st.get("op") not in OPS: bad.append(f"step {i}: unknown op {st.get('op') if isinstance(st, dict) else st!r}"); continue
        sc, w, req, opt = OPS[st["op"]]; args = st.get("args", {})
        if not isinstance(args, dict): bad.append(f"step {i}: args not an object"); continue
        for r in req:
            if r not in args and not (r in ("zone_id", "account_id", "dns_record_id") and False): bad.append(f"step {i}: missing required {r}")
        for a in args:
            if a not in req + opt: bad.append(f"step {i}: unknown arg {a}")
        ops_write |= w
    if isinstance(p.get("writes"), bool) and p["writes"] != ops_write: bad.append(f"writes flag {p['writes']} but steps imply {ops_write}")
    return bad, ops_write

def correct(p, case):
    _, _, seqs, argchecks, writes = case
    got = [s.get("op") for s in p.get("steps", [])]
    if not any(got == q for q in seqs): return False, f"ops {got} not in {seqs}"
    for op, arg, rx in argchecks:
        vals = [s.get("args", {}).get(arg) for s in p["steps"] if s.get("op") == op]
        if not any(v is not None and re.search(rx, str(v)) for v in vals): return False, f"{op}.{arg} !~ {rx} (got {vals})"
    if bool(p.get("writes")) != writes: return False, f"writes {p.get('writes')} expected {writes}"
    return True, ""

def main():
    out_path = sys.argv[1] if len(sys.argv) > 1 else os.path.join(os.path.dirname(os.path.abspath(__file__)), "last-run.json")
    lk = take_lock()
    s = socket.socket(socket.AF_UNIX); s.connect(SOCK)
    send(s, {"op": "hello", "version": 1}); recv(s)
    send(s, {"op": "status", "job": ""}); st = recv(s)
    print("engine status before:", {k: st.get(k) for k in ("loaded", "resident_mb", "queued")}, flush=True)
    system = SYSTEM + catalog()
    rows = []
    for i, case in enumerate(CASES, 1):
        intent = case[0]
        msgs = [{"role": "system", "content": system}, {"role": "user", "content": intent}]
        r1, ttft = gen(s, msgs, 1)              # prefill plus one token = first-token latency
        r, wall = gen(s, msgs, 400)
        row = {"n": i, "intent": intent, "lang": case[1], "first_token_s": round(ttft, 2) if r1.get("type") == "done" else None,
               "total_s": round(wall, 2), "type": r.get("type")}
        if r.get("type") == "done":
            row.update(prompt_tokens=r["prompt_tokens"], out_tokens=len(r["tokens"]), finish=r["finish_reason"], cost=r.get("cost"), text=r["text"])
            try:
                p = extract(r["text"]); row["parsed"] = True
                bad, _ = validate(p); row["schema_problems"] = bad; row["valid"] = not bad
                ok, why = correct(p, case) if row["valid"] else (False, "invalid"); row["correct"] = ok; row["why_wrong"] = why
            except Exception as e:
                row.update(parsed=False, valid=False, correct=False, why_wrong=f"parse: {e}", schema_problems=[])
        else:
            row.update(valid=False, correct=False, why_wrong=str(r.get("message")), parsed=False, schema_problems=[])
        rows.append(row)
        print(f"[{i}/{len(CASES)}] ttft {row['first_token_s']}s total {row['total_s']}s tok {row.get('out_tokens')} valid={row['valid']} correct={row['correct']} {row['why_wrong']}", flush=True)
    send(s, {"op": "status", "job": ""}); st = recv(s)
    print("engine status after:", {k: st.get(k) for k in ("loaded", "resident_mb", "queued")}, flush=True)
    json.dump({"date": time.strftime("%Y-%m-%d %H:%M"), "model": MODEL, "prompt_tokens": rows[0].get("prompt_tokens"), "rows": rows}, open(out_path, "w"), indent=1)
    n = len(rows); print(f"parsed {sum(r['parsed'] for r in rows)}/{n} valid {sum(r['valid'] for r in rows)}/{n} correct {sum(r['correct'] for r in rows)}/{n}")
    lk.close()

main()
