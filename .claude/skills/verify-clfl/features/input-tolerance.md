# Input tolerance

A user types loosely: typos in operation words and zone names, plurals, options in any spelling, `key=value` with a misspelled key. clfl reads it, says how it read each correction, and asks rather than guesses when two readings tie.

## Sub-features

- `tol-op-typo` "recrods" read as record, with the form score echoed.
- `tol-value-typo` "skyisnt.blu" read as skyisnt.blue, from names seen in earlier reads.
- `tol-options` `json`, `--json`; `dry`, `dry run`, `--dry-run`, `dryrun`, `-n`; `yes`, `--yes`, `-y`.
- `tol-key-typo` `znoe=abicoca.pt` read as `zone=`.
- `tol-tie` two equally good readings become a question (exit 10), not a pick.
- `tol-synonym` "entries" for records, "nuke" for purge: meaning stage, needs the engine.

## How to get to it (user POV)

- Any `clfl <words>`.

## Driving it with drive.py

Preconditions: logged in with `zone.read dns.read`; `list my zones` already ran once (so zone names are known).

- **Typos.** `drive.py $ID 30-typo -- dns recrods skyisnt.blu`. First line `reading: list_dns_records {"zone": "skyisnt.blue"}` with both corrections and their scores.
- **Option spellings.** Run the same write with `dry`, `dry run`, `--dry-run`, `dryrun`: each exits 11 with `dry: true` and 0 `tools/call`.
- **Key typo.** `drive.py $ID 31-key --pipe -- dns records znoe=abicoca.pt`. Result for `abicoca.pt`.
- **Synonym.** `drive.py $ID 32-syn --pipe -- show dns entries abicoca.pt`. With engine=off the honest answer is near or a question; with the engine it should read `list_dns_records`.

## Gotchas

- Form evidence below 0.90 counts for nothing (design.md 4). A recipe that passes on a 0.85 match is a wrong pass.
- Value corrections only know names from earlier reads. Run `list my zones` first or the typo stays literal.
- Synonyms need the engine. Before loading any model take `flock /run/user/1000/agents-gpu.lock`.
