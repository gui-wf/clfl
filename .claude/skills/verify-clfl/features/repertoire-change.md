# Repertoire change

clfl knows no tool names in its code. When the server renames, adds or removes a tool or changes a schema or scope, the same words keep working where the operation still exists, become near answers where it is gone, and a plan saved against the old shape refuses to run rather than send a wrong call.

## Sub-features

- `rep-rename` gen 1: `list_dns_records` becomes `dns_records_list`; "dns records" still reads.
- `rep-add` gen 2: `get_zone_settings` appears in `clfl tools`.
- `rep-remove` gen 3: `purge_cache` is gone; "purge cache" answers near, never a call.
- `rep-schema` gen 4: `update_dns_record` field `content` becomes `target`; a plan saved before fails as stale.
- `rep-scope` gen 5: `dns.write` becomes `dns_records.write`; the refusal names the new scope.
- `rep-notice` clfl reports the fingerprint change with added, removed, changed.

## How to get to it (user POV)

- Nothing to type: the server changes underneath. The user sees it in `clfl tools` and in replies.

## Driving it with drive.py

Preconditions: logged in with `zone.read dns.read`, generation 0. Run `$S/helpers/mutate.sh $ID` between steps; each call applies the next mutation and logs it to `$EV/mutations.jsonl`.

- **Before.** `drive.py $ID 40-tools --pipe -- tools json` and `drive.py $ID 41-plan --pipe -- update dns record zone=abicoca.pt name=www.abicoca.pt type=A content=192.0.2.20` (keep the plan id).
- **Rename.** `mutate.sh $ID`, then `drive.py $ID 42-read --pipe -- dns records skyisnt.blue`: exit 0, `op: dns_records_list`, `repertoire_changed.added: ["dns_records_list"]`.
- **Add, remove.** `mutate.sh` twice, then `drive.py $ID 43-tools -- tools` shows `get_zone_settings` and no `purge_cache`; `drive.py $ID 44-purge --pipe -- purge cache abicoca.pt` exits 2 `kind: near` and its `.server.jsonl` has no `tools/call`.
- **Schema.** `mutate.sh`, then `drive.py $ID 45-stale --pipe -- run <plan from 41> yes`: exit 2, `code: stale_plan`, problem names `content`, and no `tools/call`.
- **Scope.** `mutate.sh`, a new plan with `target=`, `run ... yes`: consent `missingScope: dns_records.write`.
- **Doctor.** `doctor.py $ID` after each mutation: `tools discovered` matches the server.

## Gotchas

- Mutations are cumulative and live (no restart), so the login survives them. `launch.sh $ID2 N` starts a fresh run already at generation N.
- After gen 3 the "two readings" tie can change: fewer tools, different scores. Expected answers above are for the stand-in's scoring; the real binary's cascade decides, and a changed answer is a finding, not a recipe to edit.
- A pass requires no change to clfl between mutations. Rebuilding the binary mid-run voids the proof.
