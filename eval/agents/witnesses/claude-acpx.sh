#!/usr/bin/env bash
# Claude Code through acpx (ACP), the shared body of the claude-* witnesses.
#   MODEL=<id> EFFORT=<low|medium|high> claude-acpx.sh <prompt-file> <workdir>
# Follows the witness contract in ../run.sh. Auth: only the current Claude access token is copied
# from ~/.claude/.credentials.json into the private HOME (no refresh token, so Guilherme's login is
# never rotated). Writes <workdir>/transcript.txt (acpx text), <workdir>/witness/events.jsonl
# (acpx json) and <workdir>/witness/model.txt (models and effort as the CLI recorded them).
set -euo pipefail
P=$(realpath "$1"); W=$(realpath "$2")
: "${MODEL:?}" "${EFFORT:?}" "${CLFL_AGENT_HOME:?}"
H=$(cd "$(dirname "$0")/.." && pwd)
OS=${OS_CONFIGURATIONS:-$HOME/os-configurations}
ACPX=$(nix build "$OS#acpx" --no-link --print-out-paths --cores 4 --max-jobs 1)/bin/acpx
ACP=$(nix build "$OS#claude-agent-acp" --no-link --print-out-paths --cores 4 --max-jobs 1)/bin/claude-agent-acp
# The Claude Code CLI binary itself, without the host's wrappers: Guilherme's `claude` adds
# --plugin-dir (pstack), a systemd scope, and a PATH with git, gh, python3, jq and node. Follow the
# wrapper chain (scripts that exec a store path) down to the first non-script, unless CLAUDE_BIN is set.
claude_bin() {
	local f; f=$(readlink -f "$(command -v claude)")
	while [ "$(head -c 2 "$f")" = '#!' ]; do
		local n; n=$(grep -ao '/nix/store/[^ "]*/bin/\.\?claude\(-wrapped\)\?' "$f" | grep -vxF "$f" | tail -n 1 || true)
		[ -n "$n" ] || { echo "claude_bin: cannot follow $f" >&2; return 1; }
		f=$n
	done
	echo "$f"
}
CLAUDE=${CLAUDE_BIN:-$(claude_bin)}
mkdir -p "$CLFL_AGENT_HOME/.claude" "$W/witness"
# the access token only, file to file, 0600; never printed
umask 077
python3 -I - "$HOME/.claude/.credentials.json" "$CLFL_AGENT_HOME/.claude/.credentials.json" <<'PY'
import json, sys, time
o = json.load(open(sys.argv[1]))["claudeAiOauth"]
if o["expiresAt"] / 1000 - time.time() < 600:
    sys.exit("claude access token expires in under 10 min; let the main session refresh it and retry")
keep = {k: o[k] for k in ("accessToken", "expiresAt", "scopes", "subscriptionType") if k in o}
json.dump({"claudeAiOauth": keep}, open(sys.argv[2], "w"))
PY
# skip first-run onboarding in the private HOME
echo '{"hasCompletedOnboarding": true, "bypassPermissionsModeAccepted": true}' >"$CLFL_AGENT_HOME/.claude.json"
cp "$P" "$W/witness/prompt.txt"
set +e
timeout -k 10 300 "$H/sandbox.sh" "$W" --setenv CLAUDE_CODE_EXECUTABLE "$CLAUDE" --setenv DISABLE_AUTOUPDATER 1 --setenv DISABLE_NON_ESSENTIAL_MODEL_CALLS 1 \
	--setenv CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC 1 -- \
	"$ACPX" --agent "$ACP" --cwd "$W" --approve-all --model "$MODEL" --allowed-tools "Bash,Read,Glob,Grep" \
	--format json --timeout 290 exec --config-option "effort=$EFFORT" -f "$W/witness/prompt.txt" \
	>"$W/witness/events.jsonl" 2>"$W/witness/stderr.txt"
rc=$?
set -e
echo "$rc" >"$W/witness/exit"
python3 -I "$H/witnesses/acpx-transcript.py" "$W/witness/events.jsonl" >"$W/transcript.txt" || true
# what the CLI itself recorded: the model of every assistant message, and the effort it ran at
python3 -I - "$CLFL_AGENT_HOME/.claude" >"$W/witness/model.txt" <<'PY' || true
import collections, glob, json, os, sys
m = collections.Counter(); eff = set()
for f in glob.glob(os.path.join(sys.argv[1], "projects", "*", "*.jsonl")):
    for l in open(f):
        try: e = json.loads(l)
        except ValueError: continue
        if e.get("type") == "assistant": m[e.get("message", {}).get("model")] += 1
        for k in ("effort", "effortLevel", "reasoningEffort"):
            if k in e: eff.add(str(e[k]))
print("models:", dict(m)); print("effort fields in session log:", sorted(eff) or "none")
PY
rm -f "$CLFL_AGENT_HOME/.claude/.credentials.json"
exit "$rc"
