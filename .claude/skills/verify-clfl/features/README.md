# clfl verification map

The maintained source for proving clfl's user-facing behavior. Read this index, then drive the matching feature file. `S=~/projects/clfl/.claude/skills/verify-clfl`, `ID` is your run id, `EV=~/projects/clfl/.verify/evidence/$ID`.

## Baseline preconditions

- `CLFL_BIN` names the clfl under test.
- `$S/helpers/launch.sh $ID` printed `READY`. Generation 0 unless the feature says otherwise.
- `$S/helpers/doctor.py $ID` has no FAIL (a `WARN login` is expected before the login feature).
- Features other than login start with a browser login: `$S/helpers/drive.py $ID 01-login -- login zone.read dns.read`.
- Never drive a run you did not launch; never point a write at the real server.

## Driving conventions

- Person path: drive without `--pipe` (PTY). Agent path: `--pipe` (JSON on stdout).
- Words are literal. Typos in a recipe are deliberate.
- Number steps `NN-name` so evidence sorts in the order it ran.

## Proof and skip reporting

- Each step's proof is `$EV/<step>.txt` (reply and exit code) plus `$EV/<step>.server.jsonl` (what reached the server).
- A write's proof also includes the state after: `server-store.json` after cleanup, or a later read step.
- A dry run is proved by zero `tools/call` lines in its `.server.jsonl`.
- A live check that was skipped is reported as skipped with doctor's reason, never as passed.
- Report a stand-in pass as a stand-in pass. See "Unverified on the real binary" in SKILL.md.

## Feature entry contract

Each file: H1, one paragraph, then exactly `Sub-features`, `How to get to it (user POV)`, `Driving it with drive.py`, `Gotchas`.

## Features

- [Login](./login.md): browser and headless login, whoami, logout with revocation, refresh.
- [Intent to plan](./intent-to-plan.md): words to a read that runs or a write plan; dry run sends nothing.
- [Refusal to one-click scope add](./refusal-scope-add.md): missingScope becomes a consent for exactly the missing scope, then the retry.
- [Input tolerance](./input-tolerance.md): typos, synonyms, option spellings, key=value.
- [Repertoire change](./repertoire-change.md): the fake's tools mutate and clfl follows without a code change.
