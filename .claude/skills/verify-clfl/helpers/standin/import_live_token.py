#!/usr/bin/env nix-shell
#! nix-shell -i python3 -p python3
"""STAND-IN ONLY. Give the stand-in a read-only live login by copying the job's access token
(no refresh token, so the job's own login is never rotated) into a private XDG tree, file to file.
  import_live_token.py <dir>     then: CLFL_LIVE_STATE=<dir>/state doctor.py live
The real clfl gets a live login through `clfl login` in Guilherme's browser instead."""
import json, os, sys, time
d = sys.argv[1]; jd = os.environ.get("CLAUDE_JOB_DIR")
tf = os.environ.get("CLFL_LIVE_TOKEN") or f"{jd}/tmp/cfmcp_token.json"
T = json.load(open(tf))
for sub in ("state/clfl", "config/clfl", "cache/clfl"): os.makedirs(os.path.join(d, sub), mode=0o700, exist_ok=True)
c = {"server": "https://mcp.cloudflare.com/mcp", "client_id": T["client_id"], "access_token": T["access_token"], "refresh_token": None,
     "scope": T.get("scope", ""), "expires_at": os.path.getmtime(tf) + int(T.get("expires_in", 3600))}
fd = os.open(os.path.join(d, "state/clfl/credentials.json"), os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
os.write(fd, json.dumps(c).encode()); os.close(fd)
open(os.path.join(d, "config/clfl/server"), "w").write(c["server"] + "\n")
print(f"imported; expires in {int(c['expires_at'] - time.time())} s")
