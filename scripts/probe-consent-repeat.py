#!/usr/bin/env nix-shell
#! nix-shell -i python3 -p python3
"""Drill for decision 0012, open questions 1 and 2. Run it yourself, in your own terminal.

  scripts/probe-consent-repeat.py [mcp-server-url]      (default https://mcp.cloudflare.com/mcp)

What it does, read-only throughout:
  1. registers ONE OAuth client (loopback redirect on 127.0.0.1) and authorizes it for a read
     scope (user:read, or the first read scope the server offers): you click in your browser;
  2. authorizes the SAME client for the SAME scope again: you say whether a consent page showed;
  3. if the second one passed silently, registers a FRESH client and authorizes once more, to see
     whether a new client brings the page back (the fallback 0012 would use);
  4. checks that the grants coexist (each token answers MCP initialize), revokes the second alone,
     checks the first still works, then revokes everything it got.
Answers come from the terminal, or, with no terminal on stdin (Claude Code's `!`), from two
buttons on the page the browser lands on. Every grant is revoked on any exit. A token is exchanged
only after the browser answered, so a run that stops before that leaves no grant behind.
It never asks for a write scope, never prints a token, and writes nothing to clfl's store or
anywhere else: the tokens live in this process only. The summary at the end is the answer."""
import base64, hashlib, http.server, json, os, secrets, shutil, subprocess, sys, threading, time
import urllib.error, urllib.parse, urllib.request

SERVER = sys.argv[1] if len(sys.argv) > 1 else "https://mcp.cloudflare.com/mcp"
UA = {"User-Agent": "clfl-probe-consent/0.1"}
READ_PREFS = ["user:read", "account:read", "zone.read"]

def req(url, data=None, headers=None, method=None):
    h = dict(UA, **(headers or {}))
    if isinstance(data, dict) and h.get("Content-Type") == "application/json": data = json.dumps(data).encode()
    elif isinstance(data, dict): data = urllib.parse.urlencode(data).encode(); h.setdefault("Content-Type", "application/x-www-form-urlencoded")
    r = urllib.request.Request(url, data, h, method=method)
    try:
        with urllib.request.urlopen(r, timeout=30) as resp: return resp.status, resp.read()
    except urllib.error.HTTPError as e: return e.code, e.read()

def jget(url):
    s, b = req(url); return json.loads(b) if s == 200 else None

o = urllib.parse.urlparse(SERVER); origin = f"{o.scheme}://{o.netloc}"
pr = jget(origin + "/.well-known/oauth-protected-resource") or {}
as_origin = (pr.get("authorization_servers") or [origin])[0].rstrip("/")
meta = jget(as_origin + "/.well-known/oauth-authorization-server") or sys.exit("no OAuth metadata at " + as_origin)
offered = meta.get("scopes_supported") or []
scope = next((s for s in READ_PREFS if s in offered), None) or next((s for s in offered if s.endswith(":read") or s.endswith(".read")), None)
if not scope or "write" in scope: sys.exit(f"no read-only scope among {offered}")
if "offline_access" in offered: scope += " offline_access"   # a refresh token, so a revoke ends the whole grant
print(f"server {SERVER}\nscope asked every time: {scope} (read only)\nrevocation endpoint: {meta.get('revocation_endpoint') or 'none advertised'}\n")

# one loopback listener for the whole run: every client registers this exact redirect
# Answers come from the terminal when stdin is one; otherwise (e.g. run under Claude Code's `!`,
# which gives no stdin) the page the browser lands on asks, with two buttons.
TTY = sys.stdin.isatty()
got = {}; ev = threading.Event(); answer = {}; aev = threading.Event()
ASK_PAGE = ("<!doctype html><meta charset=utf-8><title>clfl consent probe</title><body style='font:16px/1.5 sans-serif;max-width:36em;margin:3em auto'>"
            "<p>clfl consent probe: the server answered. Before this page, did Cloudflare show you a consent page where you had to click Authorize?</p>"
            "<p><a href='/answer?shown=1' style='font-size:20px'>I had to click Authorize</a></p>"
            "<p><a href='/answer?shown=0' style='font-size:20px'>It went through by itself</a></p>")
class CB(http.server.BaseHTTPRequestHandler):
    def log_message(s, *a): pass
    def page(s, body):
        body = body.encode()
        s.send_response(200); s.send_header("Content-Type", "text/html; charset=utf-8"); s.send_header("Content-Length", str(len(body))); s.end_headers(); s.wfile.write(body)
    def do_GET(s):
        u = urllib.parse.urlparse(s.path)
        if u.path == "/callback":
            got.clear(); got.update(urllib.parse.parse_qsl(u.query)); got["_t"] = time.time()
            s.page("<p>clfl consent probe: got it, answer in the terminal.</p>" if TTY else ASK_PAGE); ev.set(); return
        if u.path == "/answer" and not TTY:
            answer["shown"] = dict(urllib.parse.parse_qsl(u.query)).get("shown") == "1"
            s.page("<p>Noted. Back to the terminal; this tab can close.</p>"); aev.set(); return
        s.send_response(404); s.send_header("Content-Length", "0"); s.end_headers()
srv = http.server.HTTPServer(("127.0.0.1", 0), CB); threading.Thread(target=srv.serve_forever, daemon=True).start()
REDIRECT = f"http://127.0.0.1:{srv.server_address[1]}/callback"

def register():
    s, b = req(meta["registration_endpoint"], {"client_name": "clfl consent probe", "redirect_uris": [REDIRECT],
               "grant_types": ["authorization_code", "refresh_token"], "response_types": ["code"],
               "token_endpoint_auth_method": "none"}, {"Content-Type": "application/json"})
    if s not in (200, 201): sys.exit(f"client registration answered HTTP {s}")
    return json.loads(b)["client_id"]

def open_browser(url):
    b = os.environ.get("BROWSER", "").split(":")[0].split()
    cmd = b + [url] if b else (["xdg-open", url] if shutil.which("xdg-open") else None)
    if cmd: subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    else: print(f"  open this address yourself:\n  {url}")

def ask(q):
    if not TTY:
        print(q + " Answer on the page in the browser.", flush=True)
        if not aev.wait(300): sys.exit("no answer on the page in 5 minutes")
        aev.clear(); print("  answered: " + ("yes" if answer["shown"] else "no"), flush=True); return answer["shown"]
    while True:
        a = input(q + " [y/n] ").strip().lower()
        if a[:1] in ("y", "n"): return a[:1] == "y"

def authorize(client, label):
    verifier = base64.urlsafe_b64encode(secrets.token_bytes(48)).rstrip(b"=").decode()
    state = secrets.token_hex(16)
    q = {"response_type": "code", "client_id": client, "redirect_uri": REDIRECT, "scope": scope, "state": state,
         "code_challenge": base64.urlsafe_b64encode(hashlib.sha256(verifier.encode()).digest()).rstrip(b"=").decode(),
         "code_challenge_method": "S256", "resource": SERVER}
    print(f"[{label}] opening the browser. Authorize if asked (read only: {scope}).")
    ev.clear(); t0 = time.time(); open_browser(meta["authorization_endpoint"] + "?" + urllib.parse.urlencode(q))
    if not ev.wait(300): sys.exit(f"[{label}] no answer from the browser in 5 minutes")
    secs = round(got["_t"] - t0, 1)
    if got.get("state") != state: sys.exit(f"[{label}] state mismatch")
    r = {"label": label, "secs": secs}
    if "error" in got: r["error"] = got["error"]
    else:
        s, b = req(meta["token_endpoint"], {"grant_type": "authorization_code", "code": got["code"], "redirect_uri": REDIRECT,
                   "client_id": client, "code_verifier": verifier, "resource": SERVER})
        if s != 200: r["error"] = f"token exchange HTTP {s}"
        else:
            t = json.loads(b); r["granted"] = t.get("scope")
            toks.append({"client": client, **{k: t.get(k) for k in ("access_token", "refresh_token")}})
    r["shown"] = ask(f"[{label}] answered after {secs}s. Did Cloudflare show you a consent page you had to click?")
    return r

def works(tok):
    """True when the MCP server accepts the access token (initialize answers 2xx)."""
    s, _ = req(SERVER, {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18",
               "capabilities": {}, "clientInfo": {"name": "clfl-probe", "version": "0"}}},
               {"Content-Type": "application/json", "Accept": "application/json, text/event-stream", "Authorization": "Bearer " + tok["access_token"]})
    return 200 <= s < 300

def revoke(tok):
    ep = meta.get("revocation_endpoint")
    if not ep: return "no endpoint"
    out = []
    for kind in ("refresh_token", "access_token"):
        if tok.get(kind):
            s, _ = req(ep, {"token": tok[kind], "token_type_hint": kind, "client_id": tok["client"]}); out.append(s)
    return out

rounds, toks = [], []
try:
    c1 = register()
    for label in ("first authorize, client A", "repeat authorize, same client A"):
        rounds.append(authorize(c1, label))
    if rounds[1].get("shown") is False:
        rounds.append(authorize(register(), "fresh client B, same scope"))
    co = {}
    if len(toks) >= 2:
        a, b = toks[0], toks[1]
        co["both_work_before"] = [works(a), works(b)]
        co["revoke_second_http"] = revoke(b)
        co["after_revoking_second"] = {"first_works": works(a), "second_works": works(b)}
finally:
    # every grant this run got is revoked on any exit (an error, EOF, Ctrl-C)
    for t in toks:
        try: revoke(t)
        except Exception as e: print(f"revoke failed ({type(e).__name__}); revoke the client 'clfl consent probe' in the Cloudflare dashboard")
    left = [works(t) for t in toks] if toks else []
    srv.shutdown()
summary = {"server": SERVER, "scope": scope, "rounds": rounds, "coexist": co, "all_revoked_at_end": not any(left)}
print("\nRESULT " + json.dumps(summary))
r2 = rounds[1] if len(rounds) > 1 else {}
print("repeat consent on the same client: " + ("SHOWN" if r2.get("shown") else "SILENT" if r2 else "not reached"))
if len(rounds) > 2: print("fresh client brings the page back: " + ("YES" if rounds[2].get("shown") else "NO"))
