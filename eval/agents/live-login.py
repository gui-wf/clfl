#!/usr/bin/env nix-shell
#! nix-shell -i python3 -p python3
"""Give one agent-witness task a READ-ONLY clfl login on the real mcp.cloudflare.com, file to file.
  live-login.py <xdg-root>
Source: $CLFL_LIVE_TOKEN or $CLAUDE_JOB_DIR/tmp/cfmcp_token.json (the job's OAuth login). If the
access token is older than 40 min it is refreshed and the rotated pair is written back to the source
(atomic, 0600), so the job's login stays alive. The task's clfl gets:
  - the access token only (refresh = null): clfl cannot refresh or widen it;
  - scope narrowed to READ_SCOPES: clfl's guard refuses any write before anything is sent,
    even though the token itself also carries account-api-tokens.write.
No token value is ever printed."""
import fcntl, json, os, sys, time, urllib.parse, urllib.request
READ_SCOPES = {"user:read", "account:read", "zone.read", "dns.read"}
SERVER = "https://mcp.cloudflare.com/mcp"
root = sys.argv[1]
src = os.environ.get("CLFL_LIVE_TOKEN") or f"{os.environ['CLAUDE_JOB_DIR']}/tmp/cfmcp_token.json"
# one refresh at a time: two witnesses running side by side once both refreshed and Cloudflare
# answered the second with 429 "Token refresh is already in progress"
lk = os.open(os.path.dirname(os.path.abspath(src)), os.O_RDONLY); fcntl.flock(lk, fcntl.LOCK_EX)  # the source dir: no lock file left behind
T = json.load(open(src))
age = time.time() - os.path.getmtime(src)
if age > 40 * 60:
    body = urllib.parse.urlencode({"grant_type": "refresh_token", "refresh_token": T["refresh_token"],
                                   "client_id": T["client_id"], "resource": T.get("resource", SERVER)}).encode()
    req = urllib.request.Request("https://mcp.cloudflare.com/token", body, {"Content-Type": "application/x-www-form-urlencoded", "User-Agent": "clfl-eval-agents/0.1"})
    try:
        N = json.load(urllib.request.urlopen(req, timeout=20))
    except urllib.error.HTTPError as e:
        sys.exit(f"refresh refused: HTTP {e.code} {e.read()[:300]!r} (the job login needs a new browser login)")
    T.update({k: v for k, v in N.items() if k in ("access_token", "refresh_token", "expires_in", "scope", "token_type")})
    tmp = src + ".tmp"
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600); os.write(fd, json.dumps(T).encode()); os.close(fd)
    os.replace(tmp, src)
    age = 0
life = int(T.get("expires_in", 3600))
scope = " ".join(sorted(set(T.get("scope", "").split()) & READ_SCOPES))
c = {"server": SERVER, "client_id": T["client_id"], "access": T["access_token"], "refresh": None, "scope": scope,
     "expires_at": int(time.time() - age + life), "lifetime": life, "issuer": "https://mcp.cloudflare.com",
     "token_endpoint": "https://mcp.cloudflare.com/token", "revocation_endpoint": None}
for sub in ("state/clfl", "config/clfl", "cache/clfl"):
    os.makedirs(os.path.join(root, sub), mode=0o700, exist_ok=True)
fd = os.open(os.path.join(root, "state/clfl/credentials.json"), os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
os.write(fd, json.dumps(c).encode()); os.close(fd)
open(os.path.join(root, "config/clfl/server"), "w").write(SERVER + "\n")
print(f"live login: scope '{scope}', expires in {int(c['expires_at'] - time.time())} s")
