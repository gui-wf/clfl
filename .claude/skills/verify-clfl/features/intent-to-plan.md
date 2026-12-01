# Intent to plan

A user says what they want in their words. A read runs at once with how clfl read it; a write comes back as a plan with an id and is not run until the user says yes. A dry run checks and shows, and sends nothing.

## Sub-features

- `intent-read` reads run immediately, echoing the operation and arguments.
- `intent-plan` writes return a plan (exit 11 on a pipe, `run it? [y/N]` on a terminal).
- `intent-dry` `dry`, `dry run`, `--dry-run`, `dryrun` return the plan and make no `tools/call`.
- `intent-run` `clfl run <plan> yes` runs it once.
- `intent-near` words that match nothing answer with near operations, never a guess.

## How to get to it (user POV)

- `clfl <intent words> [dry]`, then `clfl run <plan> yes` or `y` at the prompt.

## Driving it with drive.py

Preconditions: logged in with `zone.read dns.read`.

- **Read.** `drive.py $ID 10-zones --pipe -- list my zones`. Exit 0, `kind: result`, both seed zones. One `tools/call` (`list_zones`).
- **Dry plan.** `drive.py $ID 11-dry --pipe -- update dns record zone=skyisnt.blue name=lifeq-demo.skyisnt.blue type=CNAME content=lifeq.pages.dev --dry-run`. Exit 11, `kind: plan`, `dry: true`. `grep -c tools/call $EV/11-dry.server.jsonl` prints 0.
- **Run.** `drive.py $ID 12-run --pipe -- run <plan id> yes`. With only `dns.read` granted this is the refusal feature; with `dns.write` granted, exit 0 and `server-store.json` shows the CNAME now `lifeq.pages.dev`.
- **Terminal prompt.** `drive.py $ID 13-prompt --expect 'run it\?' --send 'n\n' -- purge cache abicoca.pt`. Ends `not run`, exit 11, no `tools/call`.
- **Near.** `drive.py $ID 14-near --pipe -- point lifeq-demo at lifeq.pages.dev`. On a build without a meaning stage: exit 2, `kind: near`, `did not try meaning`. With the engine this should become a plan (design.md 1.2).

## Gotchas

- The stand-in has no undo, no `show` rendering beyond JSON, and no provenance beyond notes. The real binary owes all three (design.md 5).
- Do not judge dry by its exit code: check the `.server.jsonl`.
- "point X at Y" is a meaning-stage intent. A near answer there is correct for engine=off, not a failure.
