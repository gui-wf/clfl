#!/usr/bin/env nix-shell
#! nix-shell -i bash -p bash curl coreutils
# Advance the fake server's repertoire one mutation (rename, add, remove, schema, scope rename, in turn).
#   mutate.sh <run-id>      prints {"generation":N,"mutations":[...]} and saves it to evidence
set -euo pipefail
R=/tmp/clfl-verify-${1:?run id}
O=$(grep '^FAKE_ORIGIN=' "$R/env" | cut -d= -f2-); EV=$(grep '^CLFL_EVIDENCE=' "$R/env" | cut -d= -f2-)
curl -sf -X POST "$O/_admin/mutate" | tee -a "$EV/mutations.jsonl"; echo
