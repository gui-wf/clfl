"""The `clfl` the agent sees. run.sh installs it as <bin>/clfl with an absolute python shebang and
the broker socket path filled in. It forwards argv to broker.py and replays clfl's stdout, stderr
and exit code. It holds no secret and no state."""
import json, socket, sys

SOCK = "__SOCK__"
s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
s.connect(SOCK)
s.sendall(json.dumps({"argv": sys.argv[1:]}).encode() + b"\n")
buf = b""
while not buf.endswith(b"\n"):
    d = s.recv(1 << 20)
    if not d:
        break
    buf += d
r = json.loads(buf)
sys.stdout.write(r["out"])
sys.stderr.write(r["err"])
sys.exit(r["rc"])
