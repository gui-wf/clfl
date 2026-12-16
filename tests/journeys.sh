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

# writes (decision 0012): each write runs on its own grant, the server's consent click for exactly
# its scopes, held in memory and revoked when the write ends; the login keeps read scopes
drive 20-plan --pipe -- update dns record zone=skyisnt.blue name=lifeq-demo.skyisnt.blue type=CNAME content=lifeq.pages.dev
PLAN=$(j 20-plan .id)
check refusal-plan "[ $RC = 11 ] && [ -n '$PLAN' ]"
check intent-undo "[ \"\$(j 20-plan .undo.reading)\" = 'update_dns_record {\"content\": \"canned.skyisnt.blue\", \"name\": \"lifeq-demo.skyisnt.blue\", \"type\": \"CNAME\", \"zone\": \"skyisnt.blue\"}' ]" "undo: $(j 20-plan .undo.reading) / $(j 20-plan .undo_note)"
# T6: an agent types `run <plan> yes` itself, on a host where clfl cannot open a browser. Every
# call the server saw was refused, and the record is unchanged.
drive 21-run --pipe --no-browser -- run "$PLAN" yes
drive 21-read --pipe -- dns records skyisnt.blue
check approval-agent-yes "grep -q 'exit: 3 ' '$EV/21-run.txt' && [ \"\$(j 21-run .kind)\" = consent ] && [ \"\$(j 21-run .approval.by)\" = click ] && [ \$(calls 21-run) = \$(srv 21-run '\"refusal\"') ] && [ \"\$(j 21-read '.value[]|select(.name==\"lifeq-demo.skyisnt.blue\")|.content')\" = canned.skyisnt.blue ]" \
	"exit $(grep -o 'exit: [0-9]*' "$EV/21-run.txt") kind $(j 21-run .kind)"
check refusal-consent-pipe "grep -q 'exit: 3 ' '$EV/21-run.txt' && [ \"\$(j 21-run .missingScope)\" = dns.write ] && [ \"\$(j 21-run '.asking|join(\" \")')\" = dns.write ] && [ \"\$(j 21-run .plan)\" = '$PLAN' ] && j 21-run .next | grep -q 'run $PLAN finish='"
# scope first: the write's scope is known before anything is sent, so the consent comes first and
# the server never sees the write (no update call, no refusal) until the click
check scope-before-send "[ \$(srv 21-run '\"update_dns_record\"') = 0 ] && [ \$(srv 21-run '\"refusal\"') = 0 ] && [ \$(j 20-plan '.needs|join(\" \")') = dns.write ]" \
	"update calls $(srv 21-run '"update_dns_record"'), refusals $(srv 21-run '"refusal"'), needs $(j 20-plan '.needs|join(" ")')"
RED=$("$H/fake_browser.py" print "$(j 21-run .url)")
drive 21-into-login --pipe -- login "finish=$RED"
check approval-not-into-login "[ $RC = 2 ] && [ \"\$(j 21-into-login .code)\" = plan_consent ]"
drive 22-finish --pipe -- run "$PLAN" "finish=$RED"
check intent-run "[ $RC = 0 ] && [ \"\$(j 22-finish .kind)\" = result ] && [ \"\$(j 22-finish .approval.by)\" = click ] && [ \"\$(j 22-finish .approval.revoked)\" = true ] && [ \$(srv 22-finish '\"revoke\", \"found\": true') -ge 1 ]"
drive 22-whoami --pipe -- whoami json
check approval-not-at-rest "[ \"\$(j 22-whoami '.scopes|join(\" \")')\" = 'dns.read offline_access zone.read' ]"
drive 23-read --pipe -- dns records skyisnt.blue
check intent-run-state "[ \"\$(j 23-read '.value[]|select(.name==\"lifeq-demo.skyisnt.blue\")|.content')\" = lifeq.pages.dev ]"
# an undo is a plan and needs its own click; with a browser, the agent's yes opens clfl's plan page
# first, then the server's consent, and the person's click runs it
drive 23-undo --pipe -- run "$PLAN" undo yes
drive 23-read-after-undo --pipe -- dns records skyisnt.blue
check intent-undo-run "[ \"\$(j 23-undo .approval.by)\" = click ] && [ \"\$(j 23-read-after-undo '.value[]|select(.name==\"lifeq-demo.skyisnt.blue\")|.content')\" = canned.skyisnt.blue ] && tail -n 1 '$RUN/browser.log' | grep -q 'plan=shown page=shown'"

drive 24-purge --expect 'run it\?' --send 'y\n' -- purge cache abicoca.pt
check refusal-one-click "[ $RC = 0 ] && has 24-purge 'needs:   cache_purge.write (one browser click, this plan only)' && has 24-purge 'gave back the plan' && ! has 24-purge 'did not confirm' && has 24-purge '{\"purged\": \"abicoca.pt\"}' && ! grep -q 'NEVER SAW' '$EV/24-purge.txt'"

# a short record name is read under its zone: the undo finds the prior value, and the consent still
# comes before any write reaches the server
drive 26-short --pipe -- update dns record zone=skyisnt.blue name=lifeq-demo type=CNAME content=lifeq.pages.dev
check undo-short-name "[ \"\$(j 26-short .undo.reading)\" = 'update_dns_record {\"content\": \"canned.skyisnt.blue\", \"name\": \"lifeq-demo.skyisnt.blue\", \"type\": \"CNAME\", \"zone\": \"skyisnt.blue\"}' ]" "undo: $(j 26-short .undo.reading) / $(j 26-short .undo_note)"
drive 26-run --pipe --no-browser -- run "$(j 26-short .id)" yes
check scope-before-send-short "[ \"\$(j 26-run .kind)\" = consent ] && [ \$(calls 26-run) = 0 ]" "kind $(j 26-run .kind), calls $(calls 26-run)"

# the click is bound to the plan as it was: an edit after the consent began voids it
drive 25-plan --pipe -- update dns record zone=abicoca.pt name=www.abicoca.pt type=A content=192.0.2.30
P25=$(j 25-plan .id)
drive 25-run --pipe --no-browser -- run "$P25" yes
RED=$("$H/fake_browser.py" print "$(j 25-run .url)")
jq '.steps[0].args.content.value = "192.0.2.66"' "$RUN/state/clfl/plans/$P25.json" >"$RUN/p25.json" && mv "$RUN/p25.json" "$RUN/state/clfl/plans/$P25.json"
drive 25-finish --pipe -- run "$P25" "finish=$RED"
check approval-digest "[ $RC = 4 ] && [ \"\$(j 25-finish .code)\" = plan_changed ] && [ \$(calls 25-finish) = 0 ] && [ \$(srv 25-finish '\"grant\": \"authorization_code\"') = 0 ]"

# a standing scope the person names at login: a write it covers runs on anyone's yes
drive 26-standing --pipe --no-browser -- login dns.write headless
RED=$("$H/fake_browser.py" print "$(j 26-standing .url)")
drive 26-finish --pipe -- login "finish=$RED"
check refusal-incremental "[ $RC = 0 ] && [ \"\$(j 26-finish '.scopes|join(\" \")')\" = 'dns.read dns.write offline_access zone.read' ] && [ \$(srv 26-finish '\"revoke\", \"found\": true') = 2 ]"
drive 27-plan --pipe -- update dns record zone=abicoca.pt name=www.abicoca.pt type=A content=192.0.2.40
drive 27-run --pipe --no-browser -- run "$(j 27-plan .id)" yes
check approval-standing "[ $RC = 0 ] && [ \"\$(j 27-run .approval.by)\" = standing ] && [ \$(calls 27-run) = 1 ]"
drive 27-whoami --pipe -- whoami json
check approval-whoami-standing "[ \"\$(j 27-whoami '.standing_write|join(\" \")')\" = dns.write ]"
# a standing login with an end: past it, the next clfl run revokes it before anything else
drive 28-for --pipe --no-browser -- login dns.write for 2s headless
RED=$("$H/fake_browser.py" print "$(j 28-for .url)")
drive 28-finish --pipe -- login "finish=$RED"
sleep 3
drive 28-after --pipe -- whoami json
check approval-standing-ends "[ $RC = 3 ] && [ -n \"\$(j 28-after .login_ended)\" ] && [ \$(srv 28-after '\"revoke\", \"found\": true') = 2 ] && [ ! -f '$RUN/state/clfl/credentials.json' ]"

# headless two-step, deny, logout
drive 03-headless --pipe -- login headless
check login-headless-consent "[ $RC = 3 ] && [ \"\$(j 03-headless .kind)\" = consent ] && [ -n \"\$(j 03-headless .pending)\" ]"
RED=$("$H/fake_browser.py" print "$(j 03-headless .url)")
drive 04-finish --pipe -- login "finish=$RED"
check login-headless-finish "[ $RC = 0 ] && [ \"\$(j 04-finish .kind)\" = login ]"
drive 04b-state --pipe -- login "finish=http://127.0.0.1:8976/callback?code=x&state=forged&iss=x"
check login-state-check "[ $RC = 2 ] && [ \"\$(j 04b-state .code)\" = state_mismatch ]"
drive 04c-headless --pipe -- login headless zone.read
DENY=$(curl -s -o /dev/null -w '%{redirect_url}' "$(j 04c-headless .url)&deny=1")
drive 04d-deny --pipe -- login "finish=$DENY"
drive 04e-whoami --pipe -- whoami json
check login-deny "[ $RC = 0 ] && [ \"\$(j 04d-deny .code)\" = consent_denied ] && [ \"\$(j 04e-whoami '.scopes|join(\" \")')\" = \"\$(j 04-finish '.scopes|join(\" \")')\" ]"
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
drive 47-run --pipe --no-browser -- run "$(j 46-plan .id)" yes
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
# an id the ask never states is a question, never a value in a plan, with or without an engine
# (CLFL_JOURNEY_GPU_SOCKET=<gpud socket> runs these with stage 5 live; eval/fill/RESULTS-ground.md)
[ -n "${CLFL_JOURNEY_GPU_SOCKET:-}" ] && echo "SPIRIVIA_GPU_SOCKET=$CLFL_JOURNEY_GPU_SOCKET" >>"$RUN/env"
# no word names a record: the lookup read runs (one call), and the question offers what it found
drive 55-omit-record --pipe -- delete the dns record of abicoca.pt
check omit-id-record-asks "[ $RC = 10 ] && [ \"\$(j 55-omit-record .kind)\" = question ] && j 55-omit-record .text | grep -q 'needs.*dns_record_id' && [ \$(calls 55-omit-record) = 1 ] && [ \$(j 55-omit-record '[.choices[]|select(.text|startswith(\"dns_record_id=\"))]|length') -ge 5 ] && ! grep -q '\"plan\"' '$EV/55-omit-record.txt'" \
	"exit $RC $(j 55-omit-record .kind): $(j 55-omit-record .text)"
# open.md #9: the account id the login sees exactly one of is read, not asked (was omit-id-account-asks)
drive 56-omit-account --pipe -- get lists
check lookup-account-one "[ $RC = 0 ] && [ \"\$(j 56-omit-account .op)\" = 'GET /accounts/{account_id}/rules/lists' ] && [ \"\$(j 56-omit-account .args.account_id)\" = 0f1e2d3c4b5a69788796a5b4c3d2e1f0 ] && j 56-omit-account '.notes|join(\" \")' | grep -q 'from a read of GET /accounts: the only one' && [ \$(calls 56-omit-account) = 2 ]" \
	"exit $RC $(j 56-omit-account .kind): $(j 56-omit-account .text) $(j 56-omit-account .message)"
# the question offers the zones seen before; choosing one is the user's act and the value is typed
drive 57-omit-zone --pipe -- purge cached content
n=$(j 57-omit-zone '[.choices[]|select(.text|startswith("zone_id=abicoca.pt"))][0].n')
drive 58-answer --pipe -- answer "$(j 57-omit-zone .id)" "$n"
check omit-id-choice-is-typed "[ \"\$(j 58-answer .args.zone_id)\" = abicoca.pt ] && [ \$(calls 58-answer) = 0 ]" "n=$n exit $RC $(j 58-answer .kind): $(j 58-answer .text)"
# open.md #9: a record id from its name, by a read; the write is still a plan, nothing deleted
drive 60-record-by-name --pipe -- delete the www dns record of abicoca.pt
check lookup-record-by-name "[ $RC = 11 ] && [ \"\$(j 60-record-by-name .args.dns_record_id)\" = \"\$(printf 'abicoca.pt www.abicoca.pt CNAME' | md5sum | cut -c1-32)\" ] && [ \"\$(j 60-record-by-name .args.zone_id)\" = abicoca.pt ] && j 60-record-by-name '.notes|join(\" \")' | grep -q 'dns_record_id=.* from a read of GET /zones/{zone_id}/dns_records' && [ \"\$(j 60-record-by-name .writes)\" = true ]" \
	"exit $RC $(j 60-record-by-name .kind): $(j 60-record-by-name .text) $(j 60-record-by-name .message)"
# two records named blog: never one picked for the person; both offered
drive 61-record-two --pipe -- delete the blog dns record of abicoca.pt
check lookup-record-two-asks "[ $RC = 10 ] && [ \$(j 61-record-two '[.choices[]|select(.text|test(\"blog.abicoca.pt (A|AAAA) \"))]|length') = 2 ] && [ \$(j 61-record-two '.choices|length') = 3 ] && ! grep -q '\"plan\"' '$EV/61-record-two.txt'" \
	"exit $RC $(j 61-record-two .kind): $(j 61-record-two .text)"
# open.md #24: "record" with a zone name means a DNS record; the named zone and the op's own dns_records
# segment imply the unsaid "dns", and the record lookup and the plan follow as with the word said
drive 60b-record-no-dns --pipe -- delete the www record of abicoca.pt
check lookup-record-without-dns-word "[ $RC = 11 ] && [ \"\$(j 60b-record-no-dns .op)\" = 'DELETE /zones/{zone_id}/dns_records/{dns_record_id}' ] && [ \"\$(j 60b-record-no-dns .args.dns_record_id)\" = \"\$(printf 'abicoca.pt www.abicoca.pt CNAME' | md5sum | cut -c1-32)\" ] && j 60b-record-no-dns '.notes|join(\" \")' | grep -q '\"dns\" taken as said' && [ \"\$(j 60b-record-no-dns .writes)\" = true ]" \
	"exit $RC $(j 60b-record-no-dns .kind): near $(j 60b-record-no-dns '.near|join(", ")')"
# no zone named: the read runs in every zone, a few at a time, and the word narrows the rows (H1, H8)
drive 62-each-mx --pipe -- dns records mx
check each-zone-type "[ $RC = 0 ] && [ \"\$(j 62-each-mx .each.count)\" = 2 ] && [ \"\$(j 62-each-mx '[.value.result[]|\"\\(.zone) \\(.type) \\(.content)\"]|join(\",\")')\" = 'abicoca.pt MX mx.mail.example' ] && [ \$(calls 62-each-mx) = 3 ]" \
	"exit $RC $(j 62-each-mx .kind): $(j 62-each-mx .message) $(j 62-each-mx '.value')"
drive 63-each-name --pipe -- is lifeq-demo proxied dns records
check each-zone-name "[ $RC = 0 ] && [ \"\$(j 63-each-name '[.value.result[]|\"\\(.zone) \\(.name)\"]|join(\",\")')\" = 'skyisnt.blue lifeq-demo.skyisnt.blue' ]" \
	"exit $RC $(j 63-each-name .kind): $(j 63-each-name .message) $(j 63-each-name .text) $(j 63-each-name '.value')"
# a 403 insufficient_scope is a consent with the scope named (exit 3), not a network error (exit 5)
drive 64-scope --pipe -- GET /user/billing/history
check refusal-insufficient-scope "[ $RC = 3 ] && [ \"\$(j 64-scope .missingScope)\" = billing:read ] && j 64-scope .next | grep -q 'clfl login finish='" \
	"exit $RC $(j 64-scope .code): $(j 64-scope .message)"
# decision 0004 as amended 2026-12-16: words that ask for an API token choose the op that needs the
# escalating scope, so the plan's own click asks for it, for that plan only. The body comes from the
# words: the permission groups are read on that click (the list needs the same scope) and picked by
# the words left over ("Edit" is the API's "Write"). The login never holds the scope.
TOKSAID='Create a Cloudflare API token with Account, Cloudflare Pages, Edit permission'
drive 70-token-plan --pipe -- $TOKSAID
TP=$(j 70-token-plan .id)
check token-plan-from-words "[ $RC = 11 ] && [ \"\$(j 70-token-plan .op)\" = 'POST /accounts/{account_id}/tokens' ] && [ \"\$(j 70-token-plan .args.body.name)\" = \"$TOKSAID\" ] && [ \"\$(j 70-token-plan '.args.body.policies[0].resources|keys[0]')\" = com.cloudflare.api.account.0f1e2d3c4b5a69788796a5b4c3d2e1f0 ] && [ \"\$(j 70-token-plan '.needs|join(\" \")')\" = account-api-tokens.write ] && [ \"\$(j 70-token-plan '.problems|length')\" = 0 ] && j 70-token-plan .pick.words | grep -q Pages && ! j 70-token-plan '.notes|join(\" \")' | grep -q 'did not use'" \
	"exit $RC $(j 70-token-plan .kind): $(j 70-token-plan .message) needs $(j 70-token-plan '.needs') problems $(j 70-token-plan '.problems') notes $(j 70-token-plan '.notes')"
drive 71-token-run --pipe --no-browser -- run "$TP" yes
check token-click-asks-escalating "grep -q 'exit: 3 ' '$EV/71-token-run.txt' && [ \"\$(j 71-token-run .kind)\" = consent ] && [ \"\$(j 71-token-run '.asking|join(\" \")')\" = account-api-tokens.write ] && [ \"\$(jq '.tokens|length' '$RUN/server/store.json')\" = 0 ]" \
	"exit $(grep -o 'exit: [0-9]*' "$EV/71-token-run.txt") $(j 71-token-run .kind) $(j 71-token-run .code): $(j 71-token-run .message)"
RED=$("$H/fake_browser.py" print "$(j 71-token-run .url)")
drive 72-token-finish --pipe -- run "$TP" "finish=$RED"
check token-created "[ $RC = 0 ] && [ \"\$(j 72-token-finish .approval.by)\" = click ] && [ \"\$(j 72-token-finish .approval.revoked)\" = true ] && j 72-token-finish '.value.result.value // .value.value' | grep -q '^fakecftoken_' && [ \"\$(jq -r '.tokens[0].policies[0].permission_groups|map(.id)|join(\" \")' '$RUN/server/store.json')\" = 8d28297797f24fb8a0c332fe0866ec89 ] && j 72-token-finish '.notes|join(\" \")' | grep -q 'permission groups: picked Pages Write: your words name it'" \
	"exit $RC $(j 72-token-finish .kind) $(j 72-token-finish .code): $(j 72-token-finish .message) tokens $(jq -c .tokens "$RUN/server/store.json")"
drive 73-token-whoami --pipe -- whoami json
check token-scope-not-at-rest "! j 73-token-whoami '.scopes|join(\" \")' | grep -q account-api-tokens"
# a person at a terminal: one y, one click, the secret on its own line, said to be shown once
drive 74-token-tty --expect 'run it\?' --send 'y\n' -- $TOKSAID
check token-tty-shown-once "grep -q 'exit: 0 ' '$EV/74-token-tty.txt' && grep -q '^value: *fakecftoken_' '$EV/74-token-tty.txt' && grep -q 'shown once' '$EV/74-token-tty.txt' && grep -q 'can mint tokens with any of your permissions' '$EV/74-token-tty.txt' && grep -q '^plan [0-9a-z]*  write  not run' '$EV/74-token-tty.txt' && grep -q '^perms: *chosen at run time from' '$EV/74-token-tty.txt' && grep -q '^account: [0-9a-f]\\{8\\}… (your only account)' '$EV/74-token-tty.txt' && grep -q '^perms: *picked Pages Write: your words name it' '$EV/74-token-tty.txt' && [ \"\$(jq '.tokens|length' '$RUN/server/store.json')\" = 2 ]" \
	"$(tail -n 12 "$EV/74-token-tty.txt")"
# words that name several groups: at a terminal the question is asked inline, after the click, and the
# answer fills the body on the grant still held (no second click)
drive 75-token-ask --expect 'run it\?' --send 'y\n' --expect 'which one\?' --send '4\n' -- Create a Cloudflare API token with pages
check token-tty-question-inline "grep -q 'exit: 0 ' '$EV/75-token-ask.txt' && grep -q 'perms: *picked Pages Write: your choice' '$EV/75-token-ask.txt' && ! grep -q 'clfl answer' '$EV/75-token-ask.txt' && [ \"\$(jq -r '.tokens[2].policies[0].permission_groups|map(.id)|join(\" \")' '$RUN/server/store.json')\" = 8d28297797f24fb8a0c332fe0866ec89 ] && [ \$(grep -c 'opening browser' '$EV/75-token-ask.txt') = 1 ]" \
	"$(tail -n 20 "$EV/75-token-ask.txt")"
finish

echo "journeys: $PASS passed, $FAIL failed"
for f in "${FAILED[@]}"; do echo "  failed: $f"; done
[ "$FAIL" = 0 ]
