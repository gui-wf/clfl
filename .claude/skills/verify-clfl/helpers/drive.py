#!/usr/bin/env nix-shell
#! nix-shell -i python3 -p python3
"""Drive the clfl under test like a user, and record evidence for one step.

  drive.py <run-id> <step> [--pipe] [--no-browser] [--timeout S] [--expect REGEX --send TEXT]... -- <clfl words...>

Default: clfl runs on a fresh PTY (it sees a terminal, as a person's shell). --pipe: stdout is a
pipe (what an agent sees: JSON replies). Each --expect waits for REGEX in the output so far, then
types TEXT (\\n for Enter). The environment is built from nothing: only the run's env file plus
PATH, LANG and TERM, so clfl cannot reach the real HOME, display, session bus or credentials.

Writes to $CLFL_EVIDENCE:
  <step>.txt          command, mode, full transcript (input typed is marked), exit code
  <step>.server.jsonl the fake server's requests during this step (side effects, e.g. no tools/call on dry)
  index.jsonl         one line per step
Prints the transcript and exits with clfl's exit code."""
import json, os, pty, re, select, shlex, signal, subprocess, sys, time

def main():
    a = sys.argv[1:]
    if "--" not in a: sys.exit(__doc__)
    i = a.index("--"); opts, words = a[:i], a[i + 1:]
    run, step = opts[0], opts[1]; opts = opts[2:]
    pipe, timeout, script, nobrowser = False, 60.0, [], False
    while opts:
        o = opts.pop(0)
        if o == "--pipe": pipe = True
        elif o == "--timeout": timeout = float(opts.pop(0))
        elif o == "--no-browser": nobrowser = True
        elif o == "--expect": script.append([opts.pop(0), None])
        elif o == "--send": script[-1][1] = opts.pop(0).encode().decode("unicode_escape")
        else: sys.exit(f"unknown option {o}")
    R = f"/tmp/clfl-verify-{run}"
    env = dict(l.split("=", 1) for l in open(f"{R}/env").read().splitlines() if "=" in l)
    for k in ("PATH", "LANG", "NIX_PATH"):  # NIX_PATH: nix-shell shebangs (the stand-in) need it
        if k in os.environ: env[k] = os.environ[k]
    if nobrowser: env.pop("BROWSER", None)  # an agent on a host where clfl cannot open a browser
    env["TERM"] = "xterm-256color"; env["COLUMNS"] = "120"; env["LINES"] = "40"
    # clfl's store must be this run's private tree, never the real ~/.config, ~/.local/state, ~/.cache
    for k in ("HOME", "XDG_CONFIG_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME"):
        if not os.path.realpath(env.get(k, "")).startswith(os.path.realpath(R) + "/"):
            sys.exit(f"refusing: {k}={env.get(k)!r} is not inside {R}; clfl would touch a real store")
    ev = env["CLFL_EVIDENCE"]; os.makedirs(ev, exist_ok=True)
    cmd = shlex.split(env["CLFL_BIN"]) + words
    reqlog = f"{R}/server/requests.jsonl"
    mark = os.path.getsize(reqlog) if os.path.exists(reqlog) else 0
    t0 = time.time(); out = bytearray(); typed = []
    if pipe:
        p = subprocess.Popen(cmd, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE, cwd=env["HOME"], start_new_session=True)
        try: so, se = p.communicate(timeout=timeout)
        except subprocess.TimeoutExpired:
            os.killpg(p.pid, signal.SIGKILL); so, se = p.communicate(); typed.append("[timeout: killed]")
        out += so; err = se.decode(errors="replace"); code = p.returncode
    else:
        m, s = pty.openpty()
        p = subprocess.Popen(cmd, env=env, stdin=s, stdout=s, stderr=s, cwd=env["HOME"], start_new_session=True, close_fds=True)
        os.close(s); err = ""
        while True:
            if time.time() - t0 > timeout:
                os.killpg(p.pid, signal.SIGKILL); typed.append("[timeout: killed]"); break
            r, _, _ = select.select([m], [], [], 0.1)
            if r:
                try: chunk = os.read(m, 4096)
                except OSError: chunk = b""
                if not chunk: break
                out += chunk
            if script and script[0][1] is not None and re.search(script[0][0], out.decode(errors="replace")):
                pat, txt = script.pop(0); os.write(m, txt.encode()); typed.append(f"[after /{pat}/ typed {txt!r}]")
            if not r and p.poll() is not None: break
        code = p.wait(); os.close(m)
    text = out.decode(errors="replace").replace("\r\n", "\n")
    left = [s[0] for s in script]
    body = (f"$ clfl {shlex.join(words)}\n# mode: {'pipe (agent)' if pipe else 'pty (person)'}  bin: {env['CLFL_BIN']}\n"
            f"{text}" + (f"\n# stderr:\n{err}" if err else "") +
            "".join(f"\n# {t}" for t in typed) + (f"\n# NEVER SAW: {left}" if left else "") +
            f"\n# exit: {code}  ({time.time() - t0:.2f}s)\n")
    open(f"{ev}/{step}.txt", "w").write(body)
    reqs = []
    if os.path.exists(reqlog):
        with open(reqlog) as f: f.seek(mark); reqs = f.read()
        open(f"{ev}/{step}.server.jsonl", "w").write(reqs)
        reqs = reqs.splitlines()
    calls = [json.loads(l).get("tool") for l in reqs if '"tools/call"' in l]
    with open(f"{ev}/index.jsonl", "a") as f:
        f.write(json.dumps({"step": step, "words": words, "pipe": pipe, "exit": code, "server_requests": len(reqs), "tools_called": calls, "unmet_expect": left}) + "\n")
    sys.stdout.write(body)
    sys.exit(code if not left else 99)

if __name__ == "__main__": main()
