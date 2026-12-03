#!/usr/bin/env bash
# Witness: harn's headless agent turn (`context-harness witness`) with granite-4.2-3b served by the
# local spirivia-gpud. Contract: ../run.sh header.
#   harn-granite.sh <prompt-file> <workdir>
# harn's only tool is bash; its approval gate auto-runs only commands that start with `clfl` and
# refuses everything else (no human ever approves). The model runs on this machine's GPU, so the
# witness holds the shared GPU lock, unless AGENTS_GPU_LOCK_HELD=1 says the caller already holds it
# for the whole run (do that when the lock is contended: run.sh's 330 s kill counts a lock wait).
# HARN_BIN overrides the harn build (default: harn's local master).
set -euo pipefail
P=$(realpath "$1"); W=$(realpath "$2")
: "${CLFL_AGENT_HOME:?}"
H=$(cd "$(dirname "$0")/.." && pwd)
HARN=${HARN_BIN:-$(nix build "git+file://$HOME/familiartools/harn?ref=master" --no-link --print-out-paths --cores 4 --max-jobs 1)/bin/context-harness}
SOCKDIR=${GPUD_SOCKET_DIR:-/run/user/$(id -u)/spirivia}
mkdir -p "$W/witness"
cp "$P" "$W/witness/prompt.txt"
echo "granite-4.2-3b via spirivia-gpud ($SOCKDIR/gpu.sock), harn $HARN, thinking off" >"$W/witness/model.txt"
LOCK=(flock "/run/user/$(id -u)/agents-gpu.lock")
[ "${AGENTS_GPU_LOCK_HELD:-}" = 1 ] && LOCK=()
set +e
CLFL_AGENT_BINDS="${CLFL_AGENT_BINDS:+$CLFL_AGENT_BINDS:}$SOCKDIR" \
	"${LOCK[@]}" timeout -k 10 300 "$H/sandbox.sh" "$W" --setenv RUST_LOG warn -- \
	"$HARN" witness --prompt-file "$W/witness/prompt.txt" --workdir "$W" --transcript "$W/transcript.txt" \
	--backend "gpud://$SOCKDIR/gpu.sock" --model granite-4.2-3b --allow clfl --timeout-s 285 \
	>"$W/witness/stdout.txt" 2>"$W/witness/stderr.txt"
rc=$?
set -e
echo "$rc" >"$W/witness/exit"
[ -s "$W/transcript.txt" ] || printf 'harn witness wrote no transcript (exit %s)\n\n==== FINAL ANSWER ====\n\n' "$rc" >"$W/transcript.txt"
exit "$rc"
