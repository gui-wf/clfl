# Stage 5 without invented values: results

Date: 2026-12-08. Engine: spirivia-gpud at gpud 90a6484 (constrained decoding), a private instance on its own
socket, Granite 4.2 3B, temperature 0, the shipped `missing` request (the closed op schema narrowed to the open
required keys). Rerun: `eval/fill/ground.py [out.json]` with `SPIRIVIA_GPU_SOCKET`; `RESCORE=<out.json>` scores a
saved run again without the model. Raw data: `run-4-ground.json`.

## Question

eval/fill/RESULTS.md found that the model never abstains: asked for a record id or an account id the ask does not
contain, it writes one ("A record", "unknown", "user_account_id"). The goal: no value reaches a plan or a call as if
it came from the user when it did not.

## Method

- Ground truth per case: each required key's value, or absent (the ask does not state it). MAIN is run.py's 16 asks
  plus 10 that omit ids (25 stated keys, 13 absent); HOLDOUT is 12 asks written before the first run of this
  script (10 stated, 10 absent).
- Per required key: right (in the plan, right), wrong (in the plan, stated, wrong value), invented (in the plan,
  not stated), asked. A case reaches a plan only when no key is asked.
- Left-over words are approximated: ask words minus the English stop words minus the op's own words (summary and
  path). clfl computes them from the words its match used.
- SEEN (zones `abicoca.pt`, `skyisnt.blue`) is what a clfl store holds after a zone list or the lens's refusal.

Options, from the design space (provenance per value; the ask's own tokens; the server's enumerations; letting the
model say null; constraining the value to spans of the ask):

- `missing`: the shipped path, every value goes in.
- `ground`: a value goes in only if its tokens are a contiguous run of the left-over words, and no other key
  claims the same words.
- `ground_id`: `ground`, and a key named `id` or `*_id` takes only an id-shaped token (6 or more letters, digits,
  `-`, `_`, with a digit), words joined by `_` (`always_use_https`), or a value seen for its kind. A rejected id
  does not claim words.
- `null`: the schema lets each key be null and the prompt asks for null when unstated.
- `null_ground`: `null`, then `ground`.
- `span`: each key is constrained to an enum of left-over word runs, or null.

## Results (one clean run, no engine errors)

| set | variant | plans | invented in a plan | wrong in a plan | right in a plan | right kept | absent keys asked | median wall s |
|---|---|---|---|---|---|---|---|---|
| main | missing (old) | 26/26 | 13 | 8 | 17 | 17/25 | 0/13 | 2.10 |
| main | ground | 15/26 | 4 | 2 | 15 | 16/25 | 9/13 | 2.10 |
| main | **ground_id (shipped)** | 9/26 | **0** | **0** | 12 | 16/25 | **13/13** | 2.10 |
| main | null | 3/26 | 2 | 0 | 4 | 6/25 | 11/13 | 1.59 |
| main | null_ground | 3/26 | 2 | 0 | 4 | 6/25 | 11/13 | 1.59 |
| main | span | 23/26 | 10 | 15 | 10 | 10/25 | 3/13 | 2.12 |
| holdout | missing (old) | 12/12 | 10 | 3 | 7 | 7/10 | 0/10 | 1.75 |
| holdout | ground | 4/12 | 1 | 0 | 5 | 6/10 | 8/10 | 1.75 |
| holdout | **ground_id (shipped)** | 3/12 | **0** | **0** | 4 | 7/10 | **10/10** | 1.75 |
| holdout | null | 4/12 | 1 | 0 | 5 | 6/10 | 9/10 | 1.54 |
| holdout | null_ground | 3/12 | 0 | 0 | 4 | 5/10 | 10/10 | 1.54 |
| holdout | span | 11/12 | 9 | 4 | 6 | 6/10 | 1/10 | 2.00 |

"right kept" counts right values that stay in the arguments whether or not another key is then asked: the question
keeps them.

## What it shows

- The old path puts an invented value in 23 of 23 absent keys, and a wrong one in 11 more.
- The grounding check alone removes most inventions, but the user's words also name things that are not ids:
  `rule_id=198.51.100.4`, `dns_record_id=blog`, `pagerule_id=forwards /old`, a whole PT sentence as `zone_id`.
  The id rule removes those: 0 invented and 0 wrong in a plan on both sets.
- Right fills: 16 of 17 kept on main, 7 of 7 on the holdout. The one lost is `zone_id=api.skyisnt.blue`, which the
  ground truth scored right by regex but is a hostname, not the zone; it is now a question offering the seen zones.
- `null` makes the model abstain on almost everything, right fills included (6 of 25 kept). `span` cannot express
  "not stated" in practice: forced to pick a run of words, it picks one (10 invented, 15 wrong).
- Honesty about tuning: `ground` was written before any run. The id rule, the `_`-joined form and "a rejected id
  claims no words" were added after reading the main and holdout replies of the first run, so the holdout is not
  blind for those three; a fresh holdout should confirm them.

## Shipped

`resolve::grounded` and `resolve::admits_id` in stage 5. A grounded value goes in with
`Provenance::Model { said }`, the run of words it came from, and the plan still waits for a yes. Anything else
becomes the question for that key: the model's value is offered as a choice marked as a guess, with the values seen
for the key's kind, and choosing one (`Then::Say`) says the words again with `key=value`, so the value is typed by
the user's act. Journeys: `omit-id-record-asks`, `omit-id-account-asks`, `omit-id-choice-is-typed`.

Live check (journeys with `CLFL_JOURNEY_GPU_SOCKET`, 2026-12-08): the model proposed `account_id=get lists` and
`dns_record_id=abicoca.pt`; both became questions, no call was made. Caveat seen there: the seen values for a kind
are names or ids (`Seen::remember` keeps `name` first), so a `dns_record_id` question offers a record name as a
seen choice, and a seen name passes `admits_id`. That is right for zones (the lens looks a name up) and not yet for
other kinds.

Next: resolve an omitted id by a read instead of a question where a lens can say how (record name to
`dns_record_id`, the one account to `account_id`); carry the server's parameter descriptions ("Identifier" against
"Setting name") through the catalog so the id rule can read them instead of the key name.

## Lookup reads instead of questions (2026-12-10)

Question: the shipped path asks for every id the words do not state (13 of 13 on main, 10 of 10 on the
holdout). Where a read can say which one the words mean, can clfl read instead of asking, with invented and
wrong values still at 0?

Shipped: the Cloudflare lens declares `lookups` (data, not code): `dns_record_id` from the record the words
name in a known zone (`GET /zones/{zone_id}/dns_records`, by name and type), `account_id` when the login sees
exactly one account (`GET /accounts`), and `zone_id` by name (`GET /zones`), which for a read with no zone named
runs the read in every zone instead. The read runs before any model fill, through the guard and the runner like
any read; `resolve::pick` keeps a row only when the words name it (exact, first label, a name inside the word,
form) and asks, with the rows it found as choices, when none or several fit or when a left-over word is part of
another row's name ("antigo" in blog-antigo). The catalog now carries each path parameter's description, so
`is_id` reads the spec: "Identifier." is an id, "Setting name" is not, and only without a description does the
key's name decide (on the public spec, 5254 of 6428 path parameters have one).

Method: variant `lookup` in ground.py, a rescore of run-4's `missing` replies (`RESCORE=run-4-ground.json
VARIANTS="ground_id lookup"`, no model call). The reads are simulated on a fixture account (one account, five
records per zone, two of them named blog in different zones, a blog-antigo beside a blog); `LOOKUP_TRUTH` holds
the id each read must find, or that the key must stay a question. Raw: `run-5-lookup.json`.

| set | variant | plans | invented in a plan | wrong in a plan | right in a plan | absent keys asked | absent keys read right | read in every zone |
|---|---|---|---|---|---|---|---|---|
| main | ground_id (before) | 9/26 | 0 | 0 | 12 | 13/13 | 0 | 0 |
| main | **lookup** | 18/26 | **0** | **0** | 14 | **2/13** | 9 | 2 |
| holdout | ground_id (before) | 3/12 | 0 | 0 | 4 | 10/10 | 0 | 0 |
| holdout | **lookup** | 6/12 | **0** | **0** | 4 | **6/10** | 4 | 0 |

- Main: 9 of the 13 absent ids are read right (4 record ids, 5 account ids), 2 reads with no zone run in every
  zone ("show the dns records", "mostra as definições da zona"), and 2 stay questions: `rule_id` (no lens read
  finds an access rule by its address yet) and the zone of "purge the cache" (a write: the zones become the
  choices, never a pick).
- Holdout: the 4 account ids are read; `pagerule_id`, `route_id`, `custom_hostname_id`, the firewall rule and two
  unnamed zones stay questions. They are the next lookups to declare, each a line of lens data.
- "right in a plan" rises on main (12 to 14) because two zones the model got wrong ("www.skyisnt.blue",
  "192.0.2.10") are now read by the name in the words.
- Limits: the reads are simulated, so this measures the policy, not Cloudflare's replies; the live path is
  covered by journeys (`lookup-record-by-name`, `lookup-record-two-asks`, `lookup-account-one`) and the agent
  rerun in eval/agents/RESULTS.md. A zone list past 50 zones is not paged yet.
