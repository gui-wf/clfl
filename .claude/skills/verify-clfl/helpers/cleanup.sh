#!/usr/bin/env nix-shell
#! nix-shell -i bash -p bash coreutils procps
# Tear down one run: kill only the fake server process group this run started, copy the server's
# request log and store into the evidence dir, delete /tmp/clfl-verify-<id>. Evidence is kept.
#   cleanup.sh <run-id>
set -uo pipefail
ID=${1:?run id}; R=/tmp/clfl-verify-$ID
[ -d "$R" ] || { echo "no run dir $R"; exit 0; }
EV=$(grep '^CLFL_EVIDENCE=' "$R/env" | cut -d= -f2-)
if [ -s "$R/server.pid" ]; then
  P=$(cat "$R/server.pid")
  kill -- -"$P" 2>/dev/null || kill "$P" 2>/dev/null
  for _ in $(seq 25); do kill -0 "$P" 2>/dev/null || break; sleep 0.2; done
fi
# a stand-in loopback listener left by an aborted login lives in this run's tree only
pgrep -f "$R" >/dev/null && pkill -f -- "$R" 
cp "$R/server/requests.jsonl" "$EV/server-requests.jsonl" 2>/dev/null
cp "$R/server/store.json" "$EV/server-store.json" 2>/dev/null
cp "$R/browser.log" "$EV/browser.log" 2>/dev/null
cp "$R/server.log" "$EV/server.log" 2>/dev/null
# secret canary: no token the fake issued may appear anywhere in the evidence (match count only, never the value)
if [ -s "$R/server/issued" ]; then
  N=$(grep -rlF -f "$R/server/issued" "$EV" 2>/dev/null | wc -l)
  echo "token canary: $N evidence files contain an issued token" | tee "$EV/canary.txt"
fi
rm -rf "$R"
echo "cleaned $ID; evidence kept at $EV:"; ls "$EV"
