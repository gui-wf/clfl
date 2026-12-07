#!/usr/bin/env nix-shell
#! nix-shell -i bash -p bash coreutils curl util-linux python3
# Start one isolated verification run: a fake OAuth+MCP server on a random 127.0.0.1 port, a private
# HOME/XDG tree, and an evidence dir that cleanup never deletes.
#   launch.sh [run-id] [generation]      prints the run id and the env file path on the last line
# Needs CLFL_BIN (the clfl under test, a command line). Ready means: server metadata answers 200 and
# `clfl server <url>` succeeded against it.
set -euo pipefail
H=$(cd "$(dirname "$0")" && pwd)
: "${CLFL_BIN:?set CLFL_BIN to the clfl under test (e.g. $H/standin/clfl)}"
ID=${1:-$(date +%Y%m%d-%H%M%S)-$$}; GEN=${2:-0}
R=/tmp/clfl-verify-$ID
EV=${CLFL_EVIDENCE_ROOT:-$HOME/projects/clfl/.verify/evidence}/$ID
[ -e "$R" ] && { echo "run dir $R exists; pick another id or run cleanup.sh $ID" >&2; exit 1; }
mkdir -p "$R"/{server,home,config,state,cache,runtime} "$EV"; chmod 700 "$R"/runtime
setsid "$H/fake_server.py" --state "$R/server" --generation "$GEN" --ttl "${FAKE_TTL:-3600}" ${FAKE_LENS:+--lens} ${FAKE_SEED:+--seed "$FAKE_SEED"} --consent "${FAKE_CONSENT:-shown}" >"$R/server.log" 2>&1 &
echo $! >"$R/server.pid"
for _ in $(seq 100); do [ -s "$R/server/port" ] && break; sleep 0.2; done
PORT=$(cat "$R/server/port")
curl -sf "http://127.0.0.1:$PORT/.well-known/oauth-authorization-server" >/dev/null
cat >"$R/env" <<E
CLFL_VERIFY_RUN=$ID
CLFL_VERIFY_DIR=$R
CLFL_EVIDENCE=$EV
CLFL_BIN=$CLFL_BIN
FAKE_ORIGIN=http://127.0.0.1:$PORT
FAKE_MCP=http://127.0.0.1:$PORT/mcp
HOME=$R/home
XDG_CONFIG_HOME=$R/config
XDG_STATE_HOME=$R/state
XDG_CACHE_HOME=$R/cache
XDG_RUNTIME_DIR=$R/runtime
BROWSER=$H/fake_browser.py
E
cp "$R/env" "$EV/env"
"$H/drive.py" "$ID" 00-server --pipe -- server "http://127.0.0.1:$PORT/mcp" >/dev/null
echo "fake server pid $(cat "$R/server.pid") on 127.0.0.1:$PORT generation $GEN; evidence in $EV"
echo "READY $ID $R/env"
