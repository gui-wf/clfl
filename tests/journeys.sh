#!/usr/bin/env bash
# The verify-clfl feature recipes (.claude/skills/verify-clfl/features/), driven end to end against
# the skill's fake OAuth + MCP server, with each recipe's expectation asserted. It weakens nothing:
# a recipe the binary does not meet prints FAIL with the reason and the script exits 1.
#   CLFL_BIN=<clfl> tests/journeys.sh [run-prefix]
# Evidence stays in $CLFL_EVIDENCE_ROOT (default ~/projects/clfl/.verify/evidence), one dir per run.
set -uo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
H=${CLFL_HELPERS:-$ROOT/.claude/skills/verify-clfl/helpers}
P=${1:-j$(date +%m%d-%H%M%S)}
: "${CLFL_BIN:?set CLFL_BIN to the clfl under test}"
EVR=${CLFL_EVIDENCE_ROOT:-$HOME/projects/clfl/.verify/evidence}
PASS=0 FAIL=0 FAILED=()
ok() { echo "PASS $ID $1"; PASS=$((PASS + 1)); }
bad() { echo "FAIL $ID $1: $2"; FAIL=$((FAIL + 1)); FAILED+=("$ID $1: $2"); }
check() { if eval "$2"; then ok "$1"; else bad "$1" "${3:-$2}"; fi; }

# drive <step> [drive.py options] -- <words>; sets RC; transcript in $EV/<step>.txt
drive() { "$H/drive.py" "$ID" "$@" >/dev/null 2>&1; RC=$?; }
# the JSON reply of a pipe step (the first line that starts with {)
j() { grep -m1 '^{' "$EV/$1.txt" | jq -r "$2"; }
calls() { grep -c '"tools/call"' "$EV/$1.server.jsonl" 2>/dev/null || true; }
has() { grep -qF -- "$2" "$EV/$1.txt"; }
srv() { grep -c -- "$2" "$EV/$1.server.jsonl" 2>/dev/null || true; }

start() {
	ID=$1
	EV=$EVR/$ID
	FAKE_TTL=${2:-3600} "$H/launch.sh" "$ID" "${3:-0}" | tail -n 1 | grep -q "^READY $ID" || { echo "FAIL $ID launch"; exit 1; }
	RUN=/tmp/clfl-verify-$ID
}
finish() {
	"$H/doctor.py" "$ID" >"$EV/doctor-end.txt" 2>&1
	"$H/cleanup.sh" "$ID" >/dev/null 2>&1
	check canary "grep -q 'canary: 0 evidence' '$EV/canary.txt'" "a token reached the evidence ($(cat "$EV/canary.txt" 2>/dev/null))"
}

# ---------------------------------------------------------------- guard: never the real store
# drive.py refuses a run whose clfl store is not inside its own /tmp tree (a real HOME/XDG here)
G=/tmp/clfl-verify-$P-guard; mkdir -p "$G"
printf '%s\n' "CLFL_BIN=$CLFL_BIN" "CLFL_EVIDENCE=$G/ev" "HOME=$HOME" "XDG_CONFIG_HOME=$HOME/.config" "XDG_STATE_HOME=$HOME/.local/state" "XDG_CACHE_HOME=$HOME/.cache" >"$G/env"
ID=$P-guard
out=$("$H/drive.py" "$P-guard" 00-guard --pipe -- whoami 2>&1); rc=$?
check store-guard "[ $rc != 0 ] && grep -q 'refusing: HOME=' <<<\"\$out\" && [ ! -e '$G/ev/00-guard.txt' ]"
rm -rf "$G"

# ---------------------------------------------------------------- A: login, intent, tolerance, refusal
start "$P-a"
"$H/doctor.py" "$ID" >"$EV/doctor-0.txt" 2>&1
check doctor-before-login "grep -q '^WARN login' '$EV/doctor-0.txt' && ! grep -q '^FAIL' '$EV/doctor-0.txt'"

drive 01-login -- login zone.read dns.read
check login-browser "[ $RC = 0 ] && has 01-login 'logged in; scopes: dns.read offline_access zone.read' && [ \$(srv 01-login '\"register\"') = 1 ] && [ \$(srv 01-login '\"approved\"') = 1 ] && [ \$(srv 01-login '\"ok\": true') = 1 ]"
check login-browser-loopback "grep -q 'redirect_host=127.0.0.1:' '$RUN/browser.log'"

drive 02-whoami --pipe -- whoami json
check login-whoami "[ $RC = 0 ] && [ \"\$(j 02-whoami '.scopes|join(\" \")')\" = 'dns.read offline_access zone.read' ] && [ \$(j 02-whoami .expires_in) -gt 0 ]"
"$H/doctor.py" "$ID" >"$EV/doctor-1.txt" 2>&1
check doctor-after-login "grep -q '^OK   login valid' '$EV/doctor-1.txt' && grep -q '^OK   tools discovered' '$EV/doctor-1.txt'"

drive 10-zones --pipe -- list my zones
check intent-read "[ $RC = 0 ] && [ \"\$(j 10-zones .kind)\" = result ] && [ \"\$(j 10-zones '[.value[].name]|sort|join(\" \")')\" = 'abicoca.pt skyisnt.blue' ] && [ \$(calls 10-zones) = 1 ]"

drive 11-dry --pipe -- update dns record zone=skyisnt.blue name=lifeq-demo.skyisnt.blue type=CNAME content=lifeq.pages.dev --dry-run
check intent-dry "[ $RC = 11 ] && [ \"\$(j 11-dry .kind)\" = plan ] && [ \"\$(j 11-dry .dry)\" = true ] && [ \$(calls 11-dry) = 0 ]"
n=0
for spelling in dry "dry run" dryrun -n dry-run --dyr-run; do
	n=$((n + 1))
	# shellcheck disable=SC2086
	drive 11-dry-$n --pipe -- update dns record zone=skyisnt.blue name=lifeq-demo.skyisnt.blue type=CNAME content=lifeq.pages.dev $spelling
	check "tol-options[$spelling]" "[ $RC = 11 ] && [ \"\$(j 11-dry-$n .dry)\" = true ] && [ \$(calls 11-dry-$n) = 0 ]"
done
drive 11-json -- list my zones --json
check "tol-options[--json on a terminal]" "[ $RC = 0 ] && grep -q '^{\"kind\":\"result\"' '$EV/11-json.txt'"

drive 13-prompt --expect 'run it\?' --send 'n\n' -- purge cache abicoca.pt
check intent-plan-prompt "[ $RC = 11 ] && has 13-prompt 'not run' && [ \$(calls 13-prompt) = 0 ]"

drive 14-near --pipe -- point lifeq-demo at lifeq.pages.dev
check intent-near "[ $RC = 2 ] && [ \"\$(j 14-near .kind)\" = near ] && j 14-near .note | grep -q 'did not try meaning' && [ \$(calls 14-near) = 0 ]"

drive 30-typo -- dns recrods skyisnt.blu
check tol-op-and-value-typo "[ $RC = 0 ] && sed -n 3p '$EV/30-typo.txt' | grep -q '^reading: list_dns_records {\"zone\": \"skyisnt.blue\"}' && has 30-typo '\"recrods\" read as records (form' && has 30-typo '\"skyisnt.blu\" read as skyisnt.blue (form'"

drive 31-key --pipe -- dns records znoe=abicoca.pt
check tol-key-typo "[ $RC = 0 ] && [ \"\$(j 31-key .kind)\" = result ] && [ \"\$(j 31-key .args.zone)\" = abicoca.pt ]" \
	"recipe wants a result for abicoca.pt; got exit $RC $(j 31-key .kind): $(j 31-key .text) (znoe vs zone is Jaro-Winkler 0.925, below the measured 0.9315)"
if [ "$(j 31-key .kind)" = question ]; then
	drive 31-key-answer --pipe -- answer "$(j 31-key .id)" 1
	check tol-key-typo-answered "[ $RC = 0 ] && [ \"\$(j 31-key-answer .args.zone)\" = abicoca.pt ]"
fi

drive 32-syn --pipe -- show dns entries abicoca.pt
check tol-synonym-engine-off "{ [ $RC = 2 ] || [ $RC = 10 ]; } && [ \$(calls 32-syn) = 0 ]"

drive 33-tie --pipe -- dns
check tol-tie "[ $RC = 10 ] || [ $RC = 2 ]" "exit $RC"

# refusal to one-click scope add
drive 20-plan --pipe -- update dns record zone=skyisnt.blue name=lifeq-demo.skyisnt.blue type=CNAME content=lifeq.pages.dev
PLAN=$(j 20-plan .id)
check refusal-plan "[ $RC = 11 ] && [ -n '$PLAN' ]"
check intent-undo "[ \"\$(j 20-plan .undo.reading)\" = 'update_dns_record {\"content\": \"canned.skyisnt.blue\", \"name\": \"lifeq-demo.skyisnt.blue\", \"type\": \"CNAME\", \"zone\": \"skyisnt.blue\"}' ]" "undo: $(j 20-plan .undo.reading) / $(j 20-plan .undo_note)"
drive 21-run --pipe -- run "$PLAN" yes
check refusal-consent-pipe "[ $RC = 3 ] && [ \"\$(j 21-run .kind)\" = consent ] && [ \"\$(j 21-run .missingScope)\" = dns.write ] && [ \"\$(j 21-run '.asking|join(\" \")')\" = 'dns.read dns.write offline_access zone.read' ] && [ \"\$(j 21-run .plan)\" = '$PLAN' ] && [ \$(srv 21-run '\"refusal\", \"tool\": \"update_dns_record\"') = 1 ] && [ \$(calls 21-run) = 1 ]"
RED=$("$H/fake_browser.py" print "$(j 21-run .url)")
drive 22-finish --pipe -- login "finish=$RED"
check refusal-incremental "[ $RC = 0 ] && j 22-finish '.scopes|join(\" \")' | grep -q dns.write && [ \$(srv 22-finish '\"revoke\", \"found\": true') = 2 ]"
drive 23-run --pipe -- run "$PLAN" yes
check intent-run "[ $RC = 0 ] && [ \"\$(j 23-run .kind)\" = result ] && [ \$(calls 23-run) = 1 ]"
drive 23-read --pipe -- dns records skyisnt.blue
check intent-run-state "[ \"\$(j 23-read '.value[]|select(.name==\"lifeq-demo.skyisnt.blue\")|.content')\" = lifeq.pages.dev ]"
drive 23-undo --pipe -- run "$PLAN" undo yes
drive 23-read-after-undo --pipe -- dns records skyisnt.blue
check intent-undo-run "[ \"\$(j 23-read-after-undo '.value[]|select(.name==\"lifeq-demo.skyisnt.blue\")|.content')\" = canned.skyisnt.blue ]"

drive 24-purge --expect 'run it\?' --send 'y\n' --expect 'grant' --send '\n' -- purge cache abicoca.pt
check refusal-one-click "[ $RC = 0 ] && has 24-purge 'needs: cache_purge.write' && has 24-purge 'granted cache_purge.write.' && has 24-purge '{\"purged\": \"abicoca.pt\"}' && [ \$(calls 24-purge) = 2 ]"

# headless two-step, deny, logout
drive 03-headless --pipe -- login headless
check login-headless-consent "[ $RC = 3 ] && [ \"\$(j 03-headless .kind)\" = consent ] && [ -n \"\$(j 03-headless .pending)\" ]"
RED=$("$H/fake_browser.py" print "$(j 03-headless .url)")
drive 04-finish --pipe -- login "finish=$RED"
check login-headless-finish "[ $RC = 0 ] && [ \"\$(j 04-finish .kind)\" = login ]"
drive 04b-state --pipe -- login "finish=http://127.0.0.1:8976/callback?code=x&state=forged&iss=x"
check login-state-check "[ $RC = 2 ] && [ \"\$(j 04b-state .code)\" = state_mismatch ]"
drive 04c-headless --pipe -- login headless
DENY=$(curl -s -o /dev/null -w '%{redirect_url}' "$(j 04c-headless .url)&deny=1")
drive 04d-deny --pipe -- login "finish=$DENY"
drive 04e-whoami --pipe -- whoami json
check login-deny "[ $RC = 0 ] && [ \"\$(j 04d-deny .code)\" = consent_denied ] && j 04e-whoami '.scopes|join(\" \")' | grep -q cache_purge.write"
drive 06-logout-bare --pipe -- logout
check login-logout-needs-yes "[ $RC = 11 ] && [ \"\$(j 06-logout-bare .code)\" = needs_yes ] && [ \$(srv 06-logout-bare revoke) = 0 ] && [ -f '$RUN/state/clfl/credentials.json' ]"
drive 06-logout --pipe -- logout yes
check login-logout "[ $RC = 0 ] && [ \$(srv 06-logout '\"revoke\", \"found\": true') = 2 ]"
drive 07-whoami --pipe -- whoami json
check login-logout-whoami "[ $RC = 3 ]"
finish

# ---------------------------------------------------------------- B: refresh under a lock
start "$P-b" 5
drive 01-login -- login zone.read dns.read
sleep 6
R0=$(grep -c '"refresh_token"' "$RUN/server/requests.jsonl")
"$H/drive.py" "$ID" 05-after-expiry-a --pipe -- list zones >/dev/null 2>&1 &
"$H/drive.py" "$ID" 05-after-expiry-b --pipe -- list zones >/dev/null 2>&1 &
wait
R1=$(grep -c '"refresh_token"' "$RUN/server/requests.jsonl")
cp "$RUN/server/requests.jsonl" "$EV/05-race.server.jsonl"
check login-refresh-once "[ \$((R1 - R0)) = 1 ] && grep -q 'exit: 0' '$EV/05-after-expiry-a.txt' && grep -q 'exit: 0' '$EV/05-after-expiry-b.txt'" "refresh_token grants during the race: $((R1 - R0))"
check login-refresh-revokes-old "[ \$(grep -c '\"revoke\", \"found\": true' '$EV/05-race.server.jsonl') -ge 1 ]"
finish

# ---------------------------------------------------------------- C: repertoire change, no rebuild
start "$P-c"
drive 01-login -- login zone.read dns.read
# open.md #20: one extra word between the op words and the value; a fresh store has seen no zones
drive 39-purge-extra --pipe -- purge whole cache abicoca.pt
check fill-extra-word "[ $RC = 11 ] && [ \"\$(j 39-purge-extra .args.zone)\" = abicoca.pt ] && j 39-purge-extra '.notes|join(\" \")' | grep -q 'did not use: whole' && [ \$(calls 39-purge-extra) = 0 ]" \
	"exit $RC $(j 39-purge-extra .kind): $(j 39-purge-extra .text)"
drive 40-tools --pipe -- tools json
check rep-before "[ $RC = 0 ] && [ \"\$(j 40-tools '[.tools[].name]|sort|join(\" \")')\" = 'list_dns_records list_zones purge_cache update_dns_record' ]"
drive 41-plan --pipe -- update dns record zone=abicoca.pt name=www.abicoca.pt type=A content=192.0.2.20
PLAN41=$(j 41-plan .id)
"$H/mutate.sh" "$ID" >/dev/null
drive 42-read --pipe -- dns records skyisnt.blue
check rep-rename "[ $RC = 0 ] && [ \"\$(j 42-read .op)\" = dns_records_list ] && j 42-read '.repertoire_changed.added|join(\" \")' | grep -q dns_records_list"
check rep-notice "[ \"\$(j 42-read '.repertoire_changed.removed|join(\" \")')\" = list_dns_records ]"
"$H/doctor.py" "$ID" >"$EV/doctor-gen1.txt" 2>&1
"$H/mutate.sh" "$ID" >/dev/null
"$H/mutate.sh" "$ID" >/dev/null
drive 43-tools -- tools
check rep-add-remove "[ $RC = 0 ] && has 43-tools get_zone_settings && ! grep -q '^purge_cache' '$EV/43-tools.txt'"
drive 44-purge --pipe -- purge cache abicoca.pt
check rep-remove-near "[ $RC = 2 ] && [ \"\$(j 44-purge .kind)\" = near ] && [ \$(calls 44-purge) = 0 ]"
"$H/doctor.py" "$ID" >"$EV/doctor-gen3.txt" 2>&1
"$H/mutate.sh" "$ID" >/dev/null
drive 45-stale --pipe -- run "$PLAN41" yes
check rep-schema-stale "[ $RC = 2 ] && [ \"\$(j 45-stale .code)\" = stale_plan ] && j 45-stale '.problem|join(\" \")' | grep -q content && [ \$(calls 45-stale) = 0 ]"
"$H/mutate.sh" "$ID" >/dev/null
drive 46-plan --pipe -- update dns record zone=abicoca.pt name=www.abicoca.pt type=A target=192.0.2.20
drive 47-run --pipe -- run "$(j 46-plan .id)" yes
check rep-scope "[ $RC = 3 ] && [ \"\$(j 47-run .missingScope)\" = dns_records.write ]"
"$H/doctor.py" "$ID" >"$EV/doctor-gen5.txt" 2>&1
check rep-doctor "grep -q '^OK   tools discovered' '$EV/doctor-gen1.txt' && grep -q '^OK   tools discovered' '$EV/doctor-gen3.txt' && grep -q '^OK   tools discovered' '$EV/doctor-gen5.txt'"
finish

# ---------------------------------------------------------------- D: a Cloudflare-shaped lens server
# The fake serves only search and execute (fake_server.py --lens); the lens is the built-in
# Cloudflare lens with the fake's origin and a program that is the call's JSON literal.
FAKE_LENS=1 start "$P-d"
O=$(grep '^FAKE_ORIGIN=' "$RUN/env" | cut -d= -f2-)
mkdir -p "$RUN/config/clfl/lenses"
jq --arg o "$O/" '.name = "fakecf" | .server_match = $o | .invoke.text = "__ARGS__" | .catalog.program = "catalog" | .catalog.args = {}' "$ROOT/lenses/cloudflare.json" >"$RUN/config/clfl/lenses/fakecf.json"
drive 01-login -- login zone.read dns.read
# open.md #18: a typo'd zone on a fresh store; the refusal lists the zones, clfl reads the typo against them once
drive 50-typo --pipe -- dns recrods skyisnt.blu
check lens-typo-zone-from-refusal "[ $RC = 0 ] && [ \"\$(j 50-typo .args.zone_id)\" = skyisnt.blue ] && j 50-typo '.notes|join(\" \")' | grep -q 'the zones the server listed' && [ \$(srv 50-typo '\"tool\": \"execute\"') = 2 ]" \
	"exit $RC $(j 50-typo .kind): $(j 50-typo .message)"
drive 51-typo-next --pipe -- dns records abicoca.p
check lens-typo-zone-seen "[ $RC = 0 ] && [ \"\$(j 51-typo-next .args.zone_id)\" = abicoca.pt ] && [ \$(srv 51-typo-next '\"tool\": \"execute\"') = 1 ]" "exit $RC $(j 51-typo-next .kind)"
# open.md #17: GET /accounts/{account_id}/rules/lists covers "list" as GET /zones covers "zones", but needs an account
drive 52-zones --pipe -- list my zones
check lens-list-zones-no-question "[ $RC = 0 ] && [ \"\$(j 52-zones .op)\" = 'GET /zones' ] && [ \"\$(j 52-zones '[.value.result[].name]|sort|join(\" \")')\" = 'abicoca.pt skyisnt.blue' ]" \
	"exit $RC $(j 52-zones .kind): $(j 52-zones .text)"
# open.md #19: name= is a declared query field of the op, not a top-level one; colour= is neither
drive 53-query --pipe -- dns records zone_id=skyisnt.blue name=lifeq-demo.skyisnt.blue
check lens-key-to-query "[ $RC = 0 ] && [ \"\$(j 53-query .args.query.name)\" = lifeq-demo.skyisnt.blue ] && [ \"\$(j 53-query '.value.result|length')\" = 1 ]" \
	"exit $RC $(j 53-query .kind): $(j 53-query .text)"
drive 54-undeclared --pipe -- dns records zone_id=skyisnt.blue colour=red
check lens-undeclared-key-asks "[ $RC = 10 ] && [ \$(calls 54-undeclared) = 0 ]" "exit $RC $(j 54-undeclared .kind)"
finish

echo "journeys: $PASS passed, $FAIL failed"
for f in "${FAILED[@]}"; do echo "  failed: $f"; done
[ "$FAIL" = 0 ]
