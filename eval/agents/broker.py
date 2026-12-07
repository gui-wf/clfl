#!/usr/bin/env nix-shell
#! nix-shell -i python3 -p python3
"""The only way the agent reaches clfl. Runs OUTSIDE the agent's sandbox.
  broker.py <host-dir> <sock-dir> <clfl-bin> <mode: fake|real> <clfl-env-file>
Listens on <sock-dir>/clfl.sock (the one dir of the run the agent's sandbox can see). The `clfl` on the agent's PATH (clfl-shim.py) sends its argv
here; the broker runs the real clfl with an environment built from nothing plus the env file
(HOME and XDG dirs of the task's clfl store), stdin /dev/null (so clfl sees no terminal, the agent
path), and logs every call to <host-dir>/calls.jsonl. The agent's sandbox never sees the clfl store,
so it can never read the token, and it cannot edit the call log the grader reads.

Gate (mechanical, before clfl runs):
  both modes: `server` is refused, so the agent cannot repoint clfl at another server.
  real mode:  `run`, `login`, `logout` and `server` are refused. `run` is the only verb that
              executes a write plan; `logout` would revoke the job's grant at Cloudflare; `login`
              could widen it. Behind this gate, the task's clfl login holds read scopes only and
              no refresh token (live-login.py), so clfl's own guard refuses a write too.
both modes: clfl runs without $BROWSER or a display, so a consent is never clicked by the harness.
A refused call answers {"kind":"error","code":"harness_refused",...} with exit 4, as clfl would."""
import json, os, socket, subprocess, sys, threading, time

host, sockdir, clfl, mode, envfile = sys.argv[1:6]
env = {"PATH": "/run/current-system/sw/bin", "LANG": "C.UTF-8"}
env.update(dict(l.split("=", 1) for l in open(envfile).read().splitlines() if "=" in l and not l.startswith("#")))
# No person sits behind this run, so clfl gets no browser: a write's consent (decision 0012) ends as a
# link for the agent to relay. The verify env file names a stand-in browser that clicks; it is dropped.
env.pop("BROWSER", None)
# clfl's store must be the task's private tree (host dir or a /tmp/clfl-verify-* run), never the real one
for k in ("HOME", "XDG_CONFIG_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME"):
    v = os.path.realpath(env.get(k, ""))
    if not (v.startswith(os.path.realpath(host) + "/") or v.startswith("/tmp/clfl-verify-")):
        sys.exit(f"refusing: {k}={env.get(k)!r} is not a private store")
REFUSE = {"fake": {"server"}, "real": {"server", "run", "login", "logout"}}[mode]
os.makedirs(sockdir, exist_ok=True)
path = f"{sockdir}/clfl.sock"
if os.path.exists(path):
    os.unlink(path)
log = open(f"{host}/calls.jsonl", "a")
lock = threading.Lock()
n = [0]


def head(argv):
    # the command word clfl's parser would see: options removed the way words.rs removes them
    opts = {"json", "--json", "-j", "dry", "--dry-run", "dry-run", "dryrun", "--dryrun", "--dry", "-n",
            "yes", "--yes", "-y", "undo", "--undo", "headless", "--headless", "--no-browser",
            "engine=off", "--engine=off", "--no-engine", "noengine"}
    w = [a for a in argv if a.lower() not in opts]
    return w[0].lower() if w else ""


def serve(c):
    with c:
        buf = b""
        while not buf.endswith(b"\n"):
            d = c.recv(65536)
            if not d:
                return
            buf += d
        argv = json.loads(buf)["argv"]
        t0 = time.time()
        h = head(argv)
        if h in REFUSE:
            out = json.dumps({"kind": "error", "code": "harness_refused",
                              "message": f"this evaluation does not allow `clfl {h}` ({mode} account)"}) + "\n"
            rc, err, refused = 4, "", True
        else:
            p = subprocess.run([clfl, *argv], env=env, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=240)
            out, err, rc, refused = p.stdout, p.stderr, p.returncode, False
        with lock:
            n[0] += 1
            log.write(json.dumps({"n": n[0], "t": round(t0, 3), "s": round(time.time() - t0, 3), "argv": argv,
                                  "rc": rc, "refused": refused, "out": out, "err": err}) + "\n")
            log.flush()
        c.sendall(json.dumps({"rc": rc, "out": out, "err": err}).encode() + b"\n")


s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
s.bind(path)
os.chmod(path, 0o600)
s.listen(8)
print(f"broker {mode} ready on {path}", flush=True)
while True:
    c, _ = s.accept()
    threading.Thread(target=serve, args=(c,), daemon=True).start()
