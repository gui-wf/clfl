#!/usr/bin/env nix-shell
#! nix-shell -i python3 -p python3
"""Read-only health check: is this clfl worth driving?

  doctor.py <run-id>     against the run's fake server: server up, scopes_supported listed,
                         `clfl whoami` (login valid), `clfl tools` equals the server's current tools
  doctor.py live         against the real server (https://mcp.cloudflare.com), read-only:
                         metadata + scopes_supported (no token needed); initialize + tools/list with the
                         job token if one is valid (else SKIP, said plainly); and, when CLFL_LIVE_STATE
                         names an XDG state dir where the clfl under test is logged in to the real
                         server, `clfl whoami` and `clfl tools` there too.
Both modes also check the shared engine socket with hello + status only (never loads a model, so no
GPU lock is taken). Prints one line per check: OK, WARN, SKIP or FAIL. Exit 1 if any FAIL.
Never prints a token: the job token is read into memory and sent only as a header."""
import json, os, shlex, socket, struct, subprocess, sys, time, urllib.error, urllib.request

fails = 0
def say(level, what, detail=""):
    global fails
    fails += level == "FAIL"
    print(f"{level:4} {what}" + (f"  {detail}" if detail else ""), flush=True)

def get(url, timeout=10):
    return json.load(urllib.request.urlopen(urllib.request.Request(url, headers={"User-Agent": "clfl-verify-doctor"}), timeout=timeout))

def engine():
    sock = os.environ.get("SPIRIVIA_GPU_SOCKET", f"/run/user/{os.getuid()}/spirivia/gpu.sock")
    if not os.path.exists(sock): return say("WARN", "engine socket", f"{sock} absent: clfl must run engine=off (stages 1-2 only)")
    def send(s, o): j = json.dumps(o).encode(); s.sendall(struct.pack("<II", len(j), 0) + j)
    def recv(s):
        h = b""
        while len(h) < 8: h += s.recv(8 - len(h))
        jl, bl = struct.unpack("<II", h); b = b""
        while len(b) < jl + bl: b += s.recv(jl + bl - len(b))
        return json.loads(b[:jl])
    try:
        s = socket.socket(socket.AF_UNIX); s.settimeout(5); s.connect(sock)
        send(s, {"op": "hello", "version": 1}); h = recv(s)
        send(s, {"op": "status", "job": ""}); st = recv(s); s.close()
        say("OK", "engine socket", f"{sock} hello={h.get('type')} loaded={st.get('loaded')} resident_mb={st.get('resident_mb')} queued={st.get('queued')} (no model loaded by this check)")
    except Exception as e: say("WARN", "engine socket", f"{sock}: {e!r}")

def clfl(env, *words):
    cmd = shlex.split(env["CLFL_BIN"]) + list(words)
    p = subprocess.run(cmd, env=env, capture_output=True, text=True, timeout=60, stdin=subprocess.DEVNULL)
    try: return p.returncode, json.loads(p.stdout)
    except Exception: return p.returncode, {"raw": p.stdout[-400:], "stderr": p.stderr[-400:]}

def check_clfl(env, server_tools):
    code, who = clfl(env, "whoami", "json")
    if code == 0 and who.get("scopes") is not None: say("OK", "login valid", f"scopes={who['scopes']} expires_in={who.get('expires_in')}")
    elif code == 3: say("WARN", "login", "clfl is not logged in (exit 3); drive a login feature first")
    else: say("FAIL", "clfl whoami", f"exit {code}: {who}")
    code, t = clfl(env, "tools", "json")
    names = sorted(x["name"] for x in t.get("tools", [])) if code == 0 else None
    if names is None: say("WARN" if code == 3 else "FAIL", "tools discovered", f"exit {code}: {t}")
    elif server_tools is None: say("OK", "tools discovered", f"{len(names)} tools: {names}")
    elif names == sorted(server_tools): say("OK", "tools discovered", f"match server: {names}")
    else: say("FAIL", "tools discovered", f"clfl {names} != server {sorted(server_tools)}")

def run_mode(run):
    R = f"/tmp/clfl-verify-{run}"
    if not os.path.exists(f"{R}/env"): say("FAIL", "run dir", f"{R}/env missing: run launch.sh"); return
    env = dict(l.split("=", 1) for l in open(f"{R}/env").read().splitlines() if "=" in l)
    env["PATH"] = os.environ.get("PATH", ""); env["NIX_PATH"] = os.environ.get("NIX_PATH", "")
    pid = int(open(f"{R}/server.pid").read())
    try: os.kill(pid, 0); say("OK", "fake server process", f"pid {pid} (started by this run)")
    except OSError: say("FAIL", "fake server process", f"pid {pid} gone")
    try:
        md = get(env["FAKE_ORIGIN"] + "/.well-known/oauth-authorization-server")
        say("OK", "scopes_supported listed", f"{len(md['scopes_supported'])} scopes")
        store = get(env["FAKE_ORIGIN"] + "/_admin/store")
        say("OK", "fake repertoire", f"generation {store['generation']} tools {store['tools']}")
    except Exception as e: say("FAIL", "fake server answers", repr(e)); return
    check_clfl(env, store["tools"])

def live_mode():
    U = "https://mcp.cloudflare.com"
    try:
        md = get(U + "/.well-known/oauth-authorization-server")
        say("OK", "live scopes_supported listed", f"{len(md.get('scopes_supported', []))} scopes, revocation={'revocation_endpoint' in md}")
    except Exception as e: say("FAIL", "live metadata", repr(e))
    jd = os.environ.get("CLAUDE_JOB_DIR")
    tf = os.environ.get("CLFL_LIVE_TOKEN") or (f"{jd}/tmp/cfmcp_token.json" if jd else None)
    tools = None
    if not tf or not os.path.exists(tf): say("SKIP", "live login", "no job token file (CLFL_LIVE_TOKEN or $CLAUDE_JOB_DIR/tmp/cfmcp_token.json); live MCP checks skipped")
    else:
        T = json.load(open(tf)); age = time.time() - os.path.getmtime(tf)
        h = {"Authorization": "Bearer " + T["access_token"], "Content-Type": "application/json",
             "Accept": "application/json, text/event-stream", "User-Agent": "clfl-verify-doctor"}
        def rpc(body, sid=None):
            hh = dict(h, **({"Mcp-Session-Id": sid} if sid else {}))
            r = urllib.request.urlopen(urllib.request.Request(U + "/mcp", json.dumps(body).encode(), hh), timeout=30)
            raw = r.read().decode(); sid = r.headers.get("Mcp-Session-Id") or sid
            if raw.lstrip().startswith("{"): return json.loads(raw), sid
            for l in raw.splitlines():
                if l.startswith("data:"): return json.loads(l[5:]), sid
            return None, sid
        try:
            _, sid = rpc({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "clfl-verify-doctor", "version": "1"}}})
            rpc({"jsonrpc": "2.0", "method": "notifications/initialized"}, sid)
            res, _ = rpc({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}, sid)
            tools = [t["name"] for t in res["result"]["tools"]]
            say("OK", "live login valid", f"job token accepted (file age {age/60:.0f} min, scope {T.get('scope')})")
            say("OK", "live tools discovered", f"{tools}")
        except urllib.error.HTTPError as e:
            say("SKIP", "live login", f"job token rejected (HTTP {e.code}, file age {age/60:.0f} min): live MCP checks skipped")
    ls = os.environ.get("CLFL_LIVE_STATE")
    if ls and os.environ.get("CLFL_BIN"):
        base = os.path.dirname(ls.rstrip("/"))
        env = {"PATH": os.environ.get("PATH", ""), "NIX_PATH": os.environ.get("NIX_PATH", ""), "HOME": base, "XDG_STATE_HOME": ls, "XDG_CONFIG_HOME": os.path.join(base, "config"),
               "XDG_CACHE_HOME": os.path.join(base, "cache"), "CLFL_BIN": os.environ["CLFL_BIN"]}
        check_clfl(env, tools)
    else: say("SKIP", "clfl against live", "set CLFL_LIVE_STATE to an XDG state dir where CLFL_BIN is logged in to the real server")

if __name__ == "__main__":
    if len(sys.argv) < 2: sys.exit(__doc__)
    live_mode() if sys.argv[1] == "live" else run_mode(sys.argv[1])
    engine()
    sys.exit(1 if fails else 0)
