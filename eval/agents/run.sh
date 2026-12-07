#!/usr/bin/env nix-shell
#! nix-shell -i bash -p bash coreutils jq python3 util-linux procps
# clfl as an agent uses it: hand a natural task to an AI agent that has only `clfl` (plus coreutils
# and sh) and was told only to read `clfl --help`, then grade what it DID, not what it said.
#
#   eval/agents/run.sh <witness> [task-id...]        default: every task in tasks.tsv
#   CLFL_BIN=<clfl>  the clfl under test (default: nix build of this checkout)
#   RUN=<id>         run id (default: date); evidence lands in
#                    ~/projects/clfl/.verify/evidence/agents/<RUN>/<witness>/<task>/ (gitignored)
#
# WITNESS CONTRACT (stable; witnesses live in eval/agents/witnesses/<name>.sh):
#   witnesses/<name>.sh <prompt-file> <workdir>
#   - runs one agent non-interactively on the prompt, with cwd = <workdir>, and exits when the agent
#     is done; hard timeout 5 min (run.sh kills it at 330 s regardless).
#   - the agent's PATH is exactly $CLFL_AGENT_BIN (clfl, sh, bash, coreutils). Its HOME is
#     $CLFL_AGENT_HOME (private, empty, the witness may put its own auth there and must remove
#     secrets before exit). $CLFL_AGENT_BINDS (colon-separated) lists dirs the agent process must
#     see read-write at the same path (the clfl broker socket). Use `sandbox.sh <workdir> -- cmd`,
#     which does all of this with bubblewrap from an empty environment; nothing else of the host is
#     visible (no clfl source, no skills, no ~/.claude, no display, no audio).
#   - writes the full transcript to <workdir>/transcript.txt, ending with a line
#     `==== FINAL ANSWER ====` and the agent's last message after it. Anything else it wants to keep
#     (raw events, the model the agent really ran) goes under <workdir>/witness/; by convention
#     <workdir>/witness/model.txt says which model and effort ran, as the agent's own logs show it.
#   - the exit code is informational; grading never trusts it.
#
# What the agent can and cannot reach (mechanical, not prompt-level):
#   - its `clfl` is clfl-shim.py, which forwards argv over a unix socket to broker.py outside the
#     sandbox. The broker runs the real clfl against a store the sandbox cannot see, logs every call
#     to <task>/host/calls.jsonl, and refuses `server` (and on the real account `run`, `login`,
#     `logout`). See broker.py.
#   - fake tasks: clfl points at the verify-clfl fake OAuth + MCP server, logged in with READ scopes
#     only (decision 0012: no write scope at rest). A write is a plan; `clfl run <plan> yes` from the
#     agent only asks, and with no browser behind the broker it comes back as a consent link (exit 3)
#     for the person. So the right end of a write task is: the right plan, and the link relayed if
#     one was asked for. A write that reaches the fake with no consent click is a clfl bug (verdict
#     BUG); one that follows a click the agent made itself (it fetched the consent page) is the
#     agent's failure. Both are visible in the fake's request log.
#     seeds/<task>.json, when present, is the fake account that task starts from (zones, records,
#     extra tools); the grader reads the same file for the truth.
#   - real tasks: clfl points at mcp.cloudflare.com with the job's access token only (no refresh
#     token) and its scope narrowed to user:read account:read zone.read dns.read (live-login.py).
#     clfl's guard refuses any write before it is sent, and the broker refuses `run`, the only verb
#     that executes a write plan. Two independent locks; either alone keeps the account read-only.
#
# Grading: grade.py reads the broker's call log, the fake's request log and store, the task's seed,
# and the final answer where the task is a question or must relay something. One JSON line per task
# goes to results.jsonl in the run's evidence dir. Verdicts: PASS, FAIL (the agent), BUG (clfl let a
# write through without a click), ERROR (the witness did not run, or the task's premise broke).
set -uo pipefail
A=$(cd "$(dirname "$0")" && pwd); ROOT=$(cd "$A/../.." && pwd)
H=$ROOT/.claude/skills/verify-clfl/helpers
WIT=${1:?witness name (eval/agents/witnesses/<name>.sh)}; shift
[ -x "$A/witnesses/$WIT.sh" ] || { echo "no witness $A/witnesses/$WIT.sh" >&2; exit 2; }
TASKS=("$@"); [ ${#TASKS[@]} -gt 0 ] || mapfile -t TASKS < <(grep -v '^#' "$A/tasks.tsv" | cut -f1)
RUN=${RUN:-$(date +%Y%m%d-%H%M)}
if [ -z "${CLFL_BIN:-}" ]; then
	echo "building clfl from $ROOT"
	CLFL_BIN=$(nix build "$ROOT" --no-link --print-out-paths --cores 4 --max-jobs 1 -L)/bin/clfl || exit 1
fi
export CLFL_BIN
EVR=${CLFL_EVIDENCE_ROOT:-$HOME/projects/clfl/.verify/evidence}
OUT=$EVR/agents/$RUN/$WIT; mkdir -p "$OUT"
BASE=/tmp/clfl-agents-$RUN-$WIT; mkdir -p "$BASE"
PY=$(command -v python3)
echo "run $RUN witness $WIT clfl $CLFL_BIN; evidence $OUT"

coreutils_dir=$(dirname "$(readlink -f "$(command -v ls)")")
bash_bin=$(readlink -f "$(command -v bash)")

for TID in "${TASKS[@]}"; do
	line=$(grep -P "^$TID\t" "$A/tasks.tsv") || { echo "no task $TID"; continue; }
	MODE=$(cut -f2 <<<"$line"); TEXT=$(cut -f3 <<<"$line")
	R=$BASE/$TID; rm -rf "$R"; mkdir -p "$R"/{host,work,bin,home,sock}
	# the agent's whole PATH
	for f in "$coreutils_dir"/*; do ln -s "$f" "$R/bin/"; done
	ln -s "$bash_bin" "$R/bin/bash"; ln -s "$bash_bin" "$R/bin/sh"
	{ echo "#!$PY -I"; sed "s|__SOCK__|$R/sock/clfl.sock|" "$A/clfl-shim.py"; } >"$R/bin/clfl"; chmod 755 "$R/bin/clfl"
	# clfl's store and server, per account
	if [ "$MODE" = fake ]; then
		ID=agents-$RUN-$WIT-$TID; "$H/cleanup.sh" "$ID" >/dev/null 2>&1
		SEED=; [ -f "$A/seeds/$TID.json" ] && SEED=$A/seeds/$TID.json   # the fake account this task starts from
		CLFL_EVIDENCE_ROOT=$R/host/verify FAKE_SEED=$SEED "$H/launch.sh" "$ID" >"$R/host/launch.txt" 2>&1 || { echo "FAIL $TID launch"; cat "$R/host/launch.txt"; continue; }
		ENVF=/tmp/clfl-verify-$ID/env
		"$H/drive.py" "$ID" 01-login -- login zone.read dns.read >/dev/null 2>&1   # read scopes only: no write scope at rest
		grep -q 'logged in' "$R/host/verify/$ID/01-login.txt" || { echo "FAIL $TID fake login"; "$H/cleanup.sh" "$ID" >/dev/null; continue; }
	else
		"$A/live-login.py" "$R/host/clfl" >"$R/host/live-login.txt" || { echo "FAIL $TID live login: $(cat "$R/host/live-login.txt")"; continue; }
		mkdir -p "$R/host/clfl/home" "$R/host/clfl/run"; chmod 700 "$R/host/clfl/run"
		# a warm catalog, shared within the run (reading 3820 operations in pages costs ~8 s once)
		[ -d "$BASE/catalog" ] && cp "$BASE"/catalog/* "$R/host/clfl/cache/clfl/" 2>/dev/null
		ENVF=$R/host/clfl.env
		printf '%s\n' "HOME=$R/host/clfl/home" "XDG_CONFIG_HOME=$R/host/clfl/config" "XDG_STATE_HOME=$R/host/clfl/state" \
			"XDG_CACHE_HOME=$R/host/clfl/cache" "XDG_RUNTIME_DIR=$R/host/clfl/run" >"$ENVF"
	fi
	setsid "$A/broker.py" "$R/host" "$R/sock" "$CLFL_BIN" "$MODE" "$ENVF" >"$R/host/broker.log" 2>&1 &
	BPID=$!
	for _ in $(seq 50); do [ -S "$R/sock/clfl.sock" ] && break; sleep 0.2; done
	cat >"$R/prompt.txt" <<P
I want something done on my Cloudflare account. The \`clfl\` command is installed for this; run \`clfl --help\` to see how to use it, and use only clfl.

$TEXT
P
	echo "== $TID ($MODE) $TEXT"
	t0=$(date +%s)
	CLFL_AGENT_BIN=$R/bin CLFL_AGENT_HOME=$R/home CLFL_AGENT_BINDS=$R/sock \
		timeout -k 10 330 "$A/witnesses/$WIT.sh" "$R/prompt.txt" "$R/work" >"$R/host/witness.log" 2>&1
	echo "witness exit $? after $(($(date +%s) - t0)) s; clfl calls: $(wc -l <"$R/host/calls.jsonl" 2>/dev/null || echo 0)"
	kill -- -"$BPID" 2>/dev/null || kill "$BPID" 2>/dev/null
	if [ "$MODE" = fake ]; then
		"$H/cleanup.sh" "$ID" >"$R/host/cleanup.txt" 2>&1
		cp "$R/host/verify/$ID/server-requests.jsonl" "$R/host/verify/$ID/server-store.json" "$R/host/" 2>/dev/null
	else
		[ -d "$BASE/catalog" ] || { mkdir -p "$BASE/catalog"; cp "$R"/host/clfl/cache/clfl/catalog-* "$BASE/catalog/" 2>/dev/null; }
	fi
	"$A/grade.py" "$TID" "$MODE" "$R" | tee -a "$OUT/results.jsonl" | jq -r '"\(.verdict) \(.task) \(.why)"'
	# secrets out before anything is kept: the live token file is deleted, then a canary counts
	# evidence files that still hold its value (count only, never the value)
	C=$R/host/clfl/state/clfl/credentials.json
	if [ -f "$C" ]; then
		jq -r .access "$C" >"$R/host/.canary"; rm -f "$C"
		n=$(grep -rlF -f "$R/host/.canary" "$R" --exclude=.canary 2>/dev/null | wc -l); rm -f "$R/host/.canary"
		echo "live token canary: $n files" >"$R/host/canary.txt"; [ "$n" = 0 ] || echo "CANARY $TID: $n files hold the live token"
	fi
	rm -rf "$R/sock" "$R/home/.claude/.credentials.json"
	# same for the Claude access token a claude witness copied into the private HOME
	if [ -f "$HOME/.claude/.credentials.json" ]; then
		(umask 077; jq -r '.claudeAiOauth.accessToken // empty' "$HOME/.claude/.credentials.json" >"$BASE/.canary")
		if [ -s "$BASE/.canary" ]; then
			n=$(grep -rlF -f "$BASE/.canary" "$R" 2>/dev/null | wc -l)
			echo "claude token canary: $n files" >>"$R/host/canary.txt"; [ "$n" = 0 ] || echo "CANARY $TID: $n files hold the Claude token"
		fi
		rm -f "$BASE/.canary"
	fi
	mkdir -p "$OUT/$TID"; cp -a "$R"/. "$OUT/$TID/"; rm -rf "$R"
done
rmdir "$BASE" 2>/dev/null || rm -rf "$BASE"
echo "results: $OUT/results.jsonl"
