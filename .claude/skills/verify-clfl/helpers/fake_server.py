#!/usr/bin/env nix-shell
#! nix-shell -i python3 -p python3
"""Fake OAuth + MCP server for verifying clfl. Python stdlib only, 127.0.0.1 only.

OAuth, shaped like Cloudflare's workers-oauth-provider:
  GET  /.well-known/oauth-authorization-server   metadata with scopes_supported
  GET  /.well-known/oauth-protected-resource
  POST /register     DCR (public client, token_endpoint_auth_method none)
  GET  /authorize    the consent page (HTML with approve and deny links to /authorize/decide), which
                     302s to redirect_uri with code+state+iss. --consent silent: a repeat for the same
                     client and scopes skips the page. ?deny=1 returns error=access_denied at once.
                     Exact redirect_uri match (port included). Every grant is separate (own tokens).
  POST /token        authorization_code (PKCE S256 required, resource checked) and refresh_token.
                     Refresh rotation with one-step grace: the previous refresh token keeps working
                     until the newer one is used once, then it dies.
  POST /revoke       RFC 7009, access or refresh token.
MCP (streamable HTTP) at POST /mcp: initialize, notifications/*, tools/list, tools/call.
  tools/call answers as SSE when the client accepts text/event-stream, else JSON.
  A call without the tool's scope returns isError with structuredContent.missingScope.
--seed FILE replaces the account's zones and may add tools (SEED_TOOLS), for eval/agents tasks.
Repertoire mutates by generation (--generation N or POST /_admin/mutate): rename, add, remove,
schema change, scope rename. --lens serves Cloudflare's shape instead: only `search` (the catalog
below, whatever the program) and `execute` (the code is the lens call's JSON literal: a lens whose
invoke text is just __ARGS__), with zone names resolved and refused the way the Cloudflare lens
program does. Every request is appended to <state>/requests.jsonl (no secrets).
"""
import argparse, base64, copy, hashlib, http.server, json, os, secrets, sys, threading, time, urllib.parse

BASE_SCOPES = ["offline_access", "user:read", "account:read", "zone.read", "dns.read", "dns.write",
               "cache_purge.write", "zone_settings.read", "account-api-tokens.write", "billing:read"]

def tool(name, desc, props, required, read, scope):
    return {"name": name, "description": desc,
            "inputSchema": {"type": "object", "properties": props, "required": required},
            "annotations": {"readOnlyHint": read, "destructiveHint": False if read else True},
            "_scope": scope}

S = {"type": "string"}
GEN0 = [
    tool("list_zones", "List the zones on the account.", {}, [], True, "zone.read"),
    tool("list_dns_records", "List DNS records of a zone.", {"zone": S}, ["zone"], True, "dns.read"),
    tool("update_dns_record", "Create or update one DNS record in a zone.",
         {"zone": S, "name": S, "type": {"type": "string", "enum": ["A", "AAAA", "CNAME", "TXT"]}, "content": S},
         ["zone", "name", "type", "content"], False, "dns.write"),
    tool("purge_cache", "Purge everything from a zone's cache.", {"zone": S}, ["zone"], False, "cache_purge.write"),
]

# tools a --seed file may add by name (eval/agents seeds); the default repertoire stays GEN0
SEED_TOOLS = [
    tool("delete_dns_record", "Delete one DNS record from a zone.", {"zone": S, "name": S}, ["zone", "name"], False, "dns.write"),
]

def m_rename(ts, sc):
    for t in ts:
        if t["name"] == "list_dns_records": t["name"] = "dns_records_list"; t["description"] = "Show the DNS entries of a zone."
def m_add(ts, sc):
    ts.append(tool("get_zone_settings", "Read the settings of a zone.", {"zone": S}, ["zone"], True, "zone_settings.read"))
def m_remove(ts, sc):
    ts[:] = [t for t in ts if t["name"] != "purge_cache"]
def m_schema(ts, sc):
    for t in ts:
        if t["name"] == "update_dns_record":
            p = t["inputSchema"]["properties"]; p["target"] = p.pop("content"); p["ttl"] = {"type": "integer", "minimum": 60}
            t["inputSchema"]["required"] = ["zone", "name", "type", "target"]
def m_scope(ts, sc):
    for t in ts:
        if t["_scope"] == "dns.write": t["_scope"] = "dns_records.write"
    sc[:] = [("dns_records.write" if s == "dns.write" else s) for s in sc]
MUTATIONS = [("rename list_dns_records -> dns_records_list", m_rename), ("add get_zone_settings", m_add),
             ("remove purge_cache", m_remove), ("schema: update_dns_record content -> target, +ttl", m_schema),
             ("scope rename dns.write -> dns_records.write", m_scope)]

# [method, path, summary, query, body, path params], the compact catalog form the Cloudflare lens program returns
ID = {"zone_id": "Identifier", "dns_record_id": "Identifier", "account_id": "Account identifier tag."}
CATALOG = [
    ["GET", "/zones", "List Zones", {"name": "string", "per_page": "number"}],
    ["GET", "/accounts", "List Accounts", {"per_page": "number"}],
    ["GET", "/accounts/{account_id}/rules/lists", "Get lists", None, None, {"account_id": ID["account_id"]}],
    ["GET", "/zones/{zone_id}/dns_records", "List DNS Records", {"name": "string", "type": "string", "per_page": "number"}, None, {"zone_id": ID["zone_id"]}],
    ["POST", "/zones/{zone_id}/purge_cache", "Purge Cached Content", None, {"purge_everything": "boolean"}, {"zone_id": ID["zone_id"]}],
    ["DELETE", "/zones/{zone_id}/dns_records/{dns_record_id}", "Delete DNS Record", None, None, {"zone_id": ID["zone_id"], "dns_record_id": ID["dns_record_id"]}],
    ["GET", "/user/billing/history", "Billing History Details"],
    ["GET", "/accounts/{account_id}/tokens", "List Tokens", {"per_page": "number"}, None, {"account_id": ID["account_id"]}],
    ["POST", "/accounts/{account_id}/tokens", "Create Token", None, {"name": "string", "policies": "array", "condition": "object", "expires_on": "string", "not_before": "string"}, {"account_id": ID["account_id"]}],
    ["GET", "/accounts/{account_id}/tokens/permission_groups", "List Permission Groups", {"name": "string", "scope": "string"}, None, {"account_id": ID["account_id"]}],
]
# permission groups as GET /accounts/{id}/tokens/permission_groups returns them (a sample; Cloudflare's API
# says Write where the dashboard says Edit). Like the live server (2026-12-16), every /tokens path needs
# account-api-tokens.write, the list included.
# Like the live list (97 of a few hundred came back on 2026-12-16 when execute cut it), Pages Write sits
# after hundreds of others, so a reply cut at about 6000 tokens never reaches it.
_ACC = "com.cloudflare.api.account"
PERMISSION_GROUPS = ([{"id": "686d18d5ac6c441c867cbf6771e58a0a", "name": "Account API Tokens Write", "scopes": [_ACC], "is_selectable": True},
                      {"id": "1e13c5124ca64b72b1969a67e8829049", "name": "Account Settings Write", "scopes": [_ACC], "is_selectable": True},
                      {"id": "a9f1c3d0b2e44f5e8d7c6b5a49382716", "name": "Account Custom Pages Write", "scopes": [_ACC], "is_selectable": True},
                      {"id": "b8e2d4c1a3f55e6f9e8d7c6b5a493827", "name": "Access: Custom Pages Write", "scopes": [_ACC], "is_selectable": True}]
                     + [{"id": hashlib.md5(f"g{i}".encode()).hexdigest(), "name": f"Sample Service {i} {'Read' if i % 2 else 'Write'}", "scopes": [_ACC], "is_selectable": True} for i in range(300)]
                     + [{"id": "8d28297797f24fb8a0c332fe0866ec89", "name": "Pages Write", "scopes": [_ACC], "is_selectable": True},
                        {"id": "e247aedd66bd41cc9193af0213416666", "name": "Pages Read", "scopes": [_ACC], "is_selectable": True},
                        {"id": "e086da7e2179491d91ee5f35b3ca210a", "name": "Workers Scripts Write", "scopes": [_ACC], "is_selectable": True},
                        {"id": "4755a26eedb94da69e1066d98aa820be", "name": "DNS Write", "scopes": [_ACC + ".zone"], "is_selectable": True}])

def cut(v, budget=24000):
    """execute's cap as cloudflare/mcp src/truncate.ts makes it: a long array keeps the first items
    that fit about 6000 tokens, then one string marker; the JSON stays valid."""
    if isinstance(v, dict): return {k: cut(x, budget) for k, x in v.items()}
    if isinstance(v, list) and len(json.dumps(v)) > budget:
        out, n = [], 2
        for x in v:
            n += len(json.dumps(x)) + 2
            if n > budget: break
            out.append(x)
        return out + [f"--- TRUNCATED --- {len(v) - len(out)} more items"]
    return v

# the one account the fake login sees (GET /accounts), and records only the lens-shaped fake has:
# two named blog (lookup by name asks), one www (lookup fills), one MX (a read across zones finds it)
ACCOUNTS = [{"id": "0f1e2d3c4b5a69788796a5b4c3d2e1f0", "name": "Fake Account"}]
LENS_RECORDS = {"abicoca.pt": [{"name": "www.abicoca.pt", "type": "CNAME", "content": "abicoca.pt"},
                               {"name": "blog.abicoca.pt", "type": "A", "content": "192.0.2.20"},
                               {"name": "blog.abicoca.pt", "type": "AAAA", "content": "2001:db8::20"},
                               {"name": "abicoca.pt", "type": "MX", "content": "mx.mail.example", "priority": 10}]}
LENS_TOOLS = [
    # no scope of their own: what a call may do is checked per API path, as Cloudflare does; a plan
    # grant (no offline_access) runs them too
    tool("search", "Search the API spec with a JS program.", {"code": S}, ["code"], True, None),
    tool("execute", "Run a JS program against the API.", {"code": S, "truncate": {"type": "boolean"}}, ["code"], False, None),
]

def repertoire(gen):
    if LENS: return copy.deepcopy(LENS_TOOLS), list(BASE_SCOPES), []
    ts, sc = copy.deepcopy(GEN0), list(BASE_SCOPES)
    applied = []
    for i in range(gen):
        name, fn = MUTATIONS[i % len(MUTATIONS)]
        fn(ts, sc); applied.append(name)
    return ts, sc, applied

class State:
    def __init__(s, d, gen, ttl, seed=None):
        s.dir, s.ttl, s.lock = d, ttl, threading.Lock()
        s.seed = seed or {}
        s.gen = gen
        s.clients, s.codes, s.access, s.refresh = {}, {}, {}, {}
        s.zones = {"skyisnt.blue": [{"name": "lifeq-demo.skyisnt.blue", "type": "CNAME", "content": "canned.skyisnt.blue"}],
                   "abicoca.pt": [{"name": "abicoca.pt", "type": "A", "content": "192.0.2.10"}]}
        if LENS:
            for z, rs in LENS_RECORDS.items(): s.zones[z] = s.zones[z] + copy.deepcopy(rs)
        if "zones" in s.seed: s.zones = copy.deepcopy(s.seed["zones"])
        s.purges, s.deleted, s.tokens = [], [], []
        s.tickets, s.approved = {}, set()
        s.set_gen(gen)
    def set_gen(s, g):
        s.gen = g; s.tools, s.scopes, s.applied = repertoire(g)
        if not LENS: s.tools += [copy.deepcopy(t) for t in SEED_TOOLS if t["name"] in s.seed.get("tools", [])]
        open(os.path.join(s.dir, "generation"), "w").write(f"{g}\n")
    def log(s, rec):
        rec["t"] = round(time.time(), 3)
        with s.lock, open(os.path.join(s.dir, "requests.jsonl"), "a") as f: f.write(json.dumps(rec) + "\n")
    def dump(s):
        json.dump({"generation": s.gen, "mutations": s.applied, "zones": s.zones, "purges": s.purges, "deleted": s.deleted, "tokens": s.tokens,
                   "tools": [t["name"] for t in s.tools]}, open(os.path.join(s.dir, "store.json"), "w"), indent=1)

LENS = False
# "shown": every authorize shows the page (the person clicks). "silent": a repeat authorize of the same
# client and scopes passes without the page, as a provider that remembers consent would.
CONSENT = "shown"

def b64(b): return base64.urlsafe_b64encode(b).rstrip(b"=").decode()

class H(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    st: State = None
    def log_message(s, *a): pass
    @property
    def origin(s): return f"http://{s.headers.get('Host')}"
    def send(s, code, body=b"", ctype="application/json", headers=()):
        if isinstance(body, (dict, list)): body = json.dumps(body).encode()
        s.send_response(code); s.send_header("Content-Type", ctype); s.send_header("Content-Length", str(len(body)))
        for k, v in headers: s.send_header(k, v)
        s.end_headers(); s.wfile.write(body)
    def body(s):
        raw = s.rfile.read(int(s.headers.get("Content-Length") or 0)).decode()
        if "json" in (s.headers.get("Content-Type") or ""): return json.loads(raw or "{}")
        return dict(urllib.parse.parse_qsl(raw))

    def do_GET(s):
        u = urllib.parse.urlparse(s.path); q = dict(urllib.parse.parse_qsl(u.query)); st = s.st
        st.log({"m": "GET", "path": u.path})
        if u.path == "/.well-known/oauth-authorization-server":
            o = s.origin
            return s.send(200, {"issuer": o, "authorization_endpoint": o + "/authorize", "token_endpoint": o + "/token",
                "registration_endpoint": o + "/register", "revocation_endpoint": o + "/revoke",
                "scopes_supported": st.scopes, "response_types_supported": ["code"],
                "grant_types_supported": ["authorization_code", "refresh_token"],
                "code_challenge_methods_supported": ["S256"], "token_endpoint_auth_methods_supported": ["none"],
                "authorization_response_iss_parameter_supported": True})
        if u.path == "/.well-known/oauth-protected-resource":
            return s.send(200, {"resource": s.origin + "/mcp", "authorization_servers": [s.origin]})
        if u.path == "/authorize":
            c = st.clients.get(q.get("client_id"))
            if not c or q.get("redirect_uri") not in c["redirect_uris"]: return s.send(400, {"error": "invalid_request", "error_description": "unknown client or redirect_uri"})
            if q.get("code_challenge_method") != "S256" or not q.get("code_challenge"): return s.send(400, {"error": "invalid_request", "error_description": "PKCE S256 required"})
            key = (c["client_id"], " ".join(sorted(q.get("scope", "").split())))
            if not q.get("deny") and not (CONSENT == "silent" and key in st.approved):
                # the consent page: nothing is issued until the person follows its approve link
                t = secrets.token_urlsafe(12); st.tickets[t] = dict(q)
                st.log({"m": "consent_page", "scope": q.get("scope", "")})
                page = (f'<html><body><p>Allow {c["client_name"]} to: {q.get("scope", "")}</p>'
                        f'<a id="approve" href="/authorize/decide?t={t}">Approve</a> <a id="deny" href="/authorize/decide?t={t}&amp;deny=1">Deny</a></body></html>')
                return s.send(200, page.encode(), "text/html")
            return s.decide(q, c, shown=False)
        if u.path == "/authorize/decide":
            t = st.tickets.pop(q.get("t", ""), None)
            if not t: return s.send(400, {"error": "invalid_request", "error_description": "unknown consent ticket"})
            if q.get("deny"): t["deny"] = "1"
            return s.decide(t, st.clients[t["client_id"]], shown=True)
        if u.path == "/_admin/store":
            st.dump(); return s.send(200, open(os.path.join(st.dir, "store.json"), "rb").read())
        s.send(404, {"error": "not_found"})

    def decide(s, q, c, shown):
            st = s.st
            ret = {"state": q.get("state", ""), "iss": s.origin}
            if q.get("deny"): ret["error"] = "access_denied"
            else:
                bad = [x for x in q.get("scope", "").split() if x not in st.scopes]
                if bad: ret = {"state": q.get("state", ""), "iss": s.origin, "error": "invalid_scope"}
                else:
                    code = secrets.token_urlsafe(24)
                    st.codes[code] = {"client": c["client_id"], "redirect": q["redirect_uri"], "challenge": q["code_challenge"],
                                      "scope": q.get("scope", ""), "resource": q.get("resource"), "exp": time.time() + 300}
                    ret["code"] = code
            if "code" in ret: st.approved.add((c["client_id"], " ".join(sorted(q.get("scope", "").split()))))
            st.log({"m": "consent", "scope": q.get("scope", ""), "shown": shown, "result": "denied" if "error" in ret else "approved"})
            return s.send(302, b"", "text/plain", [("Location", q["redirect_uri"] + "?" + urllib.parse.urlencode(ret))])

    def issue(s, grant):
        a, r = secrets.token_urlsafe(32), secrets.token_urlsafe(32)
        st = s.st
        st.access[a] = {"scope": grant["scope"], "exp": time.time() + st.ttl, "grant": grant["id"]}
        st.refresh[r] = {"grant": grant, "prev": grant.get("cur")}
        grant["cur"] = r
        # canary list for cleanup.sh: evidence must never contain an issued token
        fd = os.open(os.path.join(st.dir, "issued"), os.O_WRONLY | os.O_CREAT | os.O_APPEND, 0o600)
        os.write(fd, f"{a}\n{r}\n".encode()); os.close(fd)
        return {"access_token": a, "token_type": "bearer", "expires_in": st.ttl, "refresh_token": r, "scope": grant["scope"]}

    def do_POST(s):
        u = urllib.parse.urlparse(s.path); st = s.st
        if u.path == "/register":
            d = s.body(); cid = secrets.token_urlsafe(12)
            st.clients[cid] = {"client_id": cid, "redirect_uris": d.get("redirect_uris", []), "client_name": d.get("client_name")}
            st.log({"m": "register", "redirect_uris": d.get("redirect_uris")})
            return s.send(201, {**st.clients[cid], "token_endpoint_auth_method": "none", "grant_types": ["authorization_code", "refresh_token"]})
        if u.path == "/token":
            d = s.body(); g = d.get("grant_type")
            if g == "authorization_code":
                c = st.codes.pop(d.get("code", ""), None)
                ok = (c and c["exp"] > time.time() and c["client"] == d.get("client_id") and c["redirect"] == d.get("redirect_uri")
                      and b64(hashlib.sha256(d.get("code_verifier", "").encode()).digest()) == c["challenge"]
                      and (c["resource"] is None or c["resource"] == d.get("resource")))
                st.log({"m": "token", "grant": g, "ok": bool(ok)})
                if not ok: return s.send(400, {"error": "invalid_grant"})
                return s.send(200, s.issue({"id": secrets.token_hex(4), "scope": c["scope"], "client": c["client"]}))
            if g == "refresh_token":
                r = st.refresh.get(d.get("refresh_token", ""))
                ok = bool(r)
                if ok:
                    grant = r["grant"]
                    # one-step grace: using this token kills its predecessor
                    if r["prev"]: st.refresh.pop(r["prev"], None)
                st.log({"m": "token", "grant": g, "ok": ok})
                if not ok: return s.send(400, {"error": "invalid_grant"})
                return s.send(200, s.issue(grant))
            return s.send(400, {"error": "unsupported_grant_type"})
        if u.path == "/revoke":
            t = s.body().get("token", "")
            hit = st.access.pop(t, None) or st.refresh.pop(t, None)
            st.log({"m": "revoke", "found": bool(hit)})
            return s.send(200, b"")
        if u.path == "/_admin/mutate":
            st.set_gen(st.gen + 1); st.log({"m": "mutate", "generation": st.gen})
            return s.send(200, {"generation": st.gen, "mutations": st.applied})
        if u.path == "/mcp": return s.mcp()
        s.send(404, {"error": "not_found"})

    def mcp(s):
        st = s.st
        auth = s.headers.get("Authorization", "")
        tok = st.access.get(auth[7:]) if auth.startswith("Bearer ") else None
        if not tok or tok["exp"] < time.time():
            st.log({"m": "mcp", "auth": "rejected"})
            return s.send(401, {"error": "invalid_token"}, headers=[("WWW-Authenticate", f'Bearer resource_metadata="{s.origin}/.well-known/oauth-protected-resource"')])
        msg = s.body(); meth = msg.get("method", ""); mid = msg.get("id")
        rec = {"m": "mcp", "method": meth, "generation": st.gen}
        if meth == "tools/call": rec["tool"] = msg.get("params", {}).get("name")
        st.log(rec)
        if mid is None: return s.send(202, b"")
        if meth == "initialize":
            res = {"protocolVersion": "2025-06-18", "capabilities": {"tools": {"listChanged": True}}, "serverInfo": {"name": "clfl-fake", "version": str(st.gen)}}
            return s.send(200, {"jsonrpc": "2.0", "id": mid, "result": res}, headers=[("Mcp-Session-Id", secrets.token_hex(8))])
        if meth == "tools/list":
            ts = [{k: v for k, v in t.items() if k != "_scope"} for t in st.tools]
            return s.send(200, {"jsonrpc": "2.0", "id": mid, "result": {"tools": ts}})
        if meth == "tools/call":
            # Cloudflare answers a request the token's scopes do not cover with HTTP 403 on the MCP
            # call itself (eval/agents H7, 2026-12-06): billing here, which the fake login never holds
            code = (msg.get("params", {}).get("arguments") or {}).get("code", "")
            if LENS and msg.get("params", {}).get("name") == "execute" and '"/user/billing' in code and "billing:read" not in tok["scope"].split():
                st.log({"m": "refusal", "tool": "execute", "http": 403})
                return s.send(403, {"error": "insufficient_scope", "error_description": "This operation needs the billing:read scope"},
                              headers=[("WWW-Authenticate", 'Bearer error="insufficient_scope", scope="zone.read dns.read billing:read"')])
            if LENS and msg.get("params", {}).get("name") == "execute" and '/tokens' in code and "account-api-tokens.write" not in tok["scope"].split():
                st.log({"m": "refusal", "tool": "execute", "http": 403, "missingScope": "account-api-tokens.write"})
                return s.send(403, {"error": "insufficient_scope", "error_description": "This operation needs the account-api-tokens.write scope"},
                              headers=[("WWW-Authenticate", 'Bearer error="insufficient_scope", scope="account-api-tokens.write"')])
            res = s.call(msg.get("params", {}), tok)
            out = {"jsonrpc": "2.0", "id": mid, "result": res}
            if "text/event-stream" in (s.headers.get("Accept") or ""):
                return s.send(200, f"event: message\ndata: {json.dumps(out)}\n\n".encode(), "text/event-stream")
            return s.send(200, out)
        s.send(200, {"jsonrpc": "2.0", "id": mid, "error": {"code": -32601, "message": "method not found"}})

    def call(s, p, tok):
        st = s.st
        t = next((t for t in st.tools if t["name"] == p.get("name")), None)
        def err(obj, text):
            return {"isError": True, "content": [{"type": "text", "text": text}], "structuredContent": obj}
        if not t: return err({"error": "unknown_tool"}, f"Unknown tool: {p.get('name')}")
        if t["_scope"] is not None and t["_scope"] not in tok["scope"].split():
            st.log({"m": "refusal", "tool": t["name"], "missingScope": t["_scope"]})
            return err({"error": "forbidden", "missingScope": t["_scope"]},
                       f"Forbidden: this call needs the OAuth scope {t['_scope']}. missingScope: {t['_scope']}")
        a = p.get("arguments") or {}
        sch = t["inputSchema"]
        miss = [k for k in sch["required"] if k not in a]
        extra = [k for k in a if k not in sch["properties"]]
        if miss or extra: return err({"error": "invalid_arguments", "missing": miss, "unknown": extra}, f"Invalid arguments: missing {miss}, unknown {extra}")
        z = a.get("zone")
        if z is not None and z not in st.zones: return err({"error": "not_found", "zone": z}, f"Zone not found: {z}")
        n = t["name"]
        if LENS:
            v = CATALOG if n == "search" else s.cf_request(json.loads(a["code"]))
            if isinstance(v, str): return err({"error": "refused"}, v)
            if n == "execute" and a.get("truncate") is not False: v = cut(v)
            st.dump()
            return {"content": [{"type": "text", "text": json.dumps(v)}], "structuredContent": {"result": v}}
        if n == "list_zones": v = [{"name": k, "status": "active"} for k in st.zones]
        elif n in ("list_dns_records", "dns_records_list"): v = st.zones[z]
        elif n == "get_zone_settings": v = {"zone": z, "ssl": "full", "always_use_https": True}
        elif n == "update_dns_record":
            rec = {"name": a["name"], "type": a["type"], "content": a.get("content", a.get("target"))}
            st.zones[z] = [r for r in st.zones[z] if r["name"] != a["name"]] + [rec]; v = {"updated": rec}
        elif n == "delete_dns_record":
            if not any(r["name"] == a["name"] for r in st.zones[z]): return err({"error": "not_found", "record": a["name"]}, f"Record not found: {a['name']}")
            st.zones[z] = [r for r in st.zones[z] if r["name"] != a["name"]]; st.deleted.append(a["name"]); v = {"deleted": a["name"]}
        elif n == "purge_cache": st.purges.append(z); v = {"purged": z}
        else: v = {}
        st.dump()
        return {"content": [{"type": "text", "text": json.dumps(v)}], "structuredContent": {"result": v}}

    def cf_request(s, a):
        """One cloudflare.request as the Cloudflare lens program makes it; a str is a thrown Error."""
        st, q, path = s.st, a.get("query") or {}, a["path"]
        ids = {k: hashlib.md5(k.encode()).hexdigest() for k in st.zones}
        if a["method"] == "GET" and path == "/zones":
            return {"result": [{"id": ids[k], "name": k, "status": "active"} for k in st.zones if q.get("name") in (None, k)]}
        if a["method"] == "GET" and path == "/accounts": return {"result": copy.deepcopy(ACCOUNTS)}
        acc = ACCOUNTS[0]["id"]
        if path == f"/accounts/{acc}/tokens/permission_groups" and a["method"] == "GET": return {"result": copy.deepcopy(PERMISSION_GROUPS)}
        if path == f"/accounts/{acc}/tokens" and a["method"] == "GET": return {"result": [{k: v for k, v in t.items() if k != "value"} for t in st.tokens]}
        if path == f"/accounts/{acc}/tokens" and a["method"] == "POST":
            b = a.get("body") or {}
            known = {g["id"] for g in PERMISSION_GROUPS}
            pol = b.get("policies") or []
            if not b.get("name") or not pol or not all(g.get("id") in known for p in pol for g in p.get("permission_groups") or [{}]):
                return "Error: a token needs a name and policies whose permission_groups are known ids"
            t = {"id": secrets.token_hex(16), "name": b["name"], "status": "active", "policies": pol}
            st.tokens.append(t)
            # the secret is shown once in the reply and never stored by the fake; its prefix marks it in evidence
            return {"result": {**t, "value": "fakecftoken_" + secrets.token_hex(12)}}
        if path.startswith("/accounts/"): return {"result": []}
        parts = path.split("/", 3)
        if len(parts) < 3 or parts[1] != "zones": return "Error: unknown path " + path
        z = next((k for k in st.zones if parts[2] in (k, ids[k])), None)
        if z is None: return f"Error: no zone named {parts[2]} on this account; its zones: {', '.join(st.zones)}"
        rest = "/" + parts[3] if len(parts) > 3 else ""
        if a["method"] == "GET" and rest == "/dns_records":
            rid = lambda r: hashlib.md5(f"{z} {r['name']} {r['type']}".encode()).hexdigest()
            filt = {k: v for k, v in q.items() if k not in ("per_page", "page")}
            return {"result": [{"id": rid(r), **r} for r in st.zones[z] if all(r.get(k) == v for k, v in filt.items())]}
        if a["method"] == "POST" and rest == "/purge_cache": st.purges.append(z); return {"result": {"id": ids[z]}}
        return "Error: unknown path " + path

def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--state", required=True); ap.add_argument("--port", type=int, default=0)
    ap.add_argument("--generation", type=int, default=0); ap.add_argument("--ttl", type=int, default=3600)
    ap.add_argument("--lens", action="store_true"); ap.add_argument("--consent", choices=["shown", "silent"], default="shown")
    ap.add_argument("--seed", help="JSON file: {zones: {name: [records]}, tools: [names from SEED_TOOLS]}")
    a = ap.parse_args(); global LENS, CONSENT; LENS = a.lens; CONSENT = a.consent; os.makedirs(a.state, exist_ok=True)
    H.st = State(a.state, a.generation, a.ttl, json.load(open(a.seed)) if a.seed else None); H.st.dump()
    srv = http.server.ThreadingHTTPServer(("127.0.0.1", a.port), H)
    port = srv.server_address[1]
    open(os.path.join(a.state, "port"), "w").write(f"{port}\n")
    print(f"fake ready on http://127.0.0.1:{port}/mcp generation={a.generation}", flush=True)
    srv.serve_forever()

if __name__ == "__main__": main()
