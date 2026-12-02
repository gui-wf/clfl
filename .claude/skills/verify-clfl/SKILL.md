---
name: verify-clfl
description: Drive the clfl CLI (AI-native Cloudflare MCP client) as a person at a terminal and as an agent on a pipe, against a fake OAuth + MCP server whose tools mutate, and capture evidence. Use to prove any clfl change or feature, to check a clfl build is worth driving (doctor), or for live read-only checks against mcp.cloudflare.com.
---

# verify-clfl

clfl is a single CLI (`clfl <intent words>`, see `docs/design.md` 1.1 and 1.3). A user touches it two ways: a person in a terminal (prompts like `run it? [y/N]`) and an agent with stdout on a pipe (one JSON document per reply, exit codes 0, 2, 3, 4, 5, 10, 11). Both are driven here. There is no long-lived clfl process: "launch" starts a fake server and a private HOME/XDG tree, and every drive step runs clfl fresh.

The target is whatever `CLFL_BIN` names (a command line). The Rust binary: `CLFL_BIN=$(nix build ~/projects/clfl --no-link --print-out-paths)/bin/clfl`. The stand-in (`helpers/standin/clfl`) still proves the harness itself. `tests/journeys.sh` drives every recipe below and asserts it.

All helpers are in `$S/helpers/`, where `S=~/projects/clfl/.claude/skills/verify-clfl`. They carry their own dependencies (nix-shell shebangs). Run them from bash.

## Rules that are not negotiable

- Never write to the real Cloudflare account. Live checks (`doctor.py live`) are read-only: metadata, `initialize`, `tools/list`. Never `tools/call` against the real server from this skill.
- Never print a token. The fake records every token it issues in a 0600 canary list, and cleanup reports how many evidence files contain one (must be 0).
- Ports are 127.0.0.1 only, picked at random. `$BROWSER` is `helpers/fake_browser.py`, which refuses any host but 127.0.0.1, so nothing opens on his display. Nothing makes sound.
- The engine socket `/run/user/1000/spirivia/gpu.sock` is shared with other agents. The doctor sends only `hello` and `status` (no model loads, no GPU lock). Anything that would make the engine load a model first takes `flock /run/user/1000/agents-gpu.lock`.
- Kill only what the run started: cleanup kills the process group recorded in the run's `server.pid`.
- Two runs can go side by side: each has its own id, port, `/tmp/clfl-verify-<id>/` tree and evidence dir.

## Launch

```bash
S=~/projects/clfl/.claude/skills/verify-clfl
export CLFL_BIN=$S/helpers/standin/clfl     # or the real binary, e.g. ~/projects/clfl/target/release/clfl
$S/helpers/launch.sh <run-id> [generation]  # generation 0 = base repertoire
```

Ready when the last line is `READY <run-id> /tmp/clfl-verify-<run-id>/env`. By then the fake answered its OAuth metadata and `clfl server <fake url>` succeeded (evidence step `00-server`). Options: `FAKE_TTL=5` makes access tokens expire after 5 s, to drive refresh. `CLFL_EVIDENCE_ROOT` moves the evidence root.

The fake (`helpers/fake_server.py`, docs in its header) serves DCR, authorize (auto-approves, `iss` in the redirect, exact redirect match), token with PKCE S256 and `resource`, refresh rotation with the one-step grace of workers-oauth-provider (the previous refresh token dies when the new one is first used), revocation, and MCP `initialize`, `tools/list`, `tools/call` (SSE when the client accepts `text/event-stream`). Base tools: `list_zones`, `list_dns_records`, `update_dns_record`, `purge_cache`, each needing one scope. A call without it returns `isError` with `structuredContent.missingScope`. Seed zones: `skyisnt.blue` (CNAME `lifeq-demo.skyisnt.blue -> canned.skyisnt.blue`), `abicoca.pt`.

## Doctor

```bash
$S/helpers/doctor.py <run-id>   # fake up, scopes_supported listed, clfl whoami (login valid), clfl tools == server tools, engine socket
$S/helpers/doctor.py live       # mcp.cloudflare.com, read-only; see below
```

One line per check: `OK`, `WARN`, `SKIP`, `FAIL`; exit 1 on any FAIL. `WARN login` before a login step is expected. Run it first whenever anything looks off.

Live mode reads the job token from `$CLFL_LIVE_TOKEN` or `$CLAUDE_JOB_DIR/tmp/cfmcp_token.json`. A missing or rejected token prints `SKIP` with the reason, never a failure, and nothing live is claimed. To check the clfl under test against the live server, set `CLFL_LIVE_STATE` to an XDG state dir where it is logged in to `https://mcp.cloudflare.com/mcp`. For the real binary that login is Guilherme's browser click. For the stand-in only: `L=$(mktemp -d); $S/helpers/standin/import_live_token.py $L; CLFL_LIVE_STATE=$L/state $S/helpers/doctor.py live; rm -rf $L` (copies the access token file to file, no refresh token, so the job's login is never rotated).

## Drive

```bash
$S/helpers/drive.py <run-id> <step> [--pipe] [--timeout S] [--expect REGEX --send TEXT]... -- <clfl words...>
```

- Without `--pipe`, clfl runs on a fresh PTY: the person path. `--expect 'run it\?' --send 'y\n'` answers prompts. An expect that never matched makes drive exit 99 and is written as `# NEVER SAW`.
- With `--pipe`, stdout is a pipe: the agent path, JSON replies.
- The environment is built from nothing: the run's env file plus PATH, LANG, NIX_PATH, TERM. HOME and XDG dirs are private to the run. No DISPLAY, WAYLAND_DISPLAY or DBUS.
- `helpers/fake_browser.py print <url>` plays the user approving a consent URL in headless mode and prints the address they land on. `helpers/mutate.sh <run-id>` advances the fake's repertoire one mutation, live.

Recipes per feature are in [features/README.md](features/README.md). Use the feature file, not memory.

## Evidence

Lives in `~/projects/clfl/.verify/evidence/<run-id>/` (gitignored) and survives cleanup. Per step, `drive.py` writes:

- `<step>.txt`: the words, mode, full transcript, typed input, exit code, time.
- `<step>.server.jsonl`: every request the fake saw during that step. This is the side-effect proof: a dry run has no `tools/call` line, a write has exactly one, a consent shows `"m": "consent"`.
- `index.jsonl`: one line per step with exit code and the tools called.

Cleanup adds `server-requests.jsonl`, `server-store.json` (the fake account's final state: records, purges, generation), `browser.log`, `mutations.jsonl`, `canary.txt`. Also save doctor output: `doctor.py <id> | tee $EV/doctor.txt`.

Proof standards: drive the user's words through the real entry point, not internal calls. Capture the action and the state it produced (the reply and `server-store.json` or a second read). For a dry run, prove from `<step>.server.jsonl` that nothing was sent, not from the word "dry". A stale or failing journey reports the failure, with the reason in the feature's Gotchas. Never weaken a journey to make it pass.

## Cleanup

```bash
$S/helpers/cleanup.sh <run-id>
```

Kills the run's fake server process group, copies server logs into evidence, runs the token canary, deletes `/tmp/clfl-verify-<run-id>`, and lists the evidence it kept. Run it after every failed attempt too.

## Status on the real binary

The stand-in proved the harness; the Rust binary was driven through the same recipes on 2 Dec 2026 with `tests/journeys.sh` (47 of 48 checks pass; evidence `.verify/evidence/final-1015-{a,b,c}/`, and the same run in the sandbox as `nix flake check`'s `journeys`). Per item of the former unverified list:

1. Passes: `clfl server <url>` is stored and used (`00-server`, every later step).
2. Passes: browser login via `$BROWSER`, 127.0.0.1 listener, DCR, PKCE S256, `resource`, state and iss (`01-login`, `browser.log`, `04b-state` forged state refused).
3. Passes: headless consent, exit 3, then `login finish=` (`03-headless`, `04-finish`); deny keeps the old login (`04d-deny`, `04e-whoami`).
4. Passes: `whoami json`, `tools json` (`02-whoami`, `40-tools`, doctor files).
5. Passes: stage 1 and 2 reads run at once with corrections echoed (`10-zones`, `30-typo`). The key typo `znoe=` is a question, not a read: Jaro-Winkler 0.925 is below the measured 0.9315, so `tol-key-typo` fails as written; answering the question reads it (`31-key`, `31-key-answer`).
6. Passes: writes are plans, exit 11; every dry spelling sends no `tools/call` (`11-dry*`, `13-prompt`).
7. Passes: one `tools/call` per run, missingScope to consent for granted plus needed on a pipe, one key in a terminal (`21-run`, `22-finish`, `23-run`, `24-purge`).
8. Passes: rename found, removal near, stale plan refused with the diff, renamed scope named (`42-read` to `47-run`, run c).
9. Passes: two processes after expiry refresh once, old refresh token revoked, logout revokes both (run b `05-race.server.jsonl`, `06-logout`).
10. Not verified: no live login made in Guilherme's browser exists, and the job token was rejected (`doctor.py live`, SKIP). Needs his click: `clfl login` against the default server.
11. Passes: tool calls answered as SSE are parsed (every `tools/call` step; the client accepts `text/event-stream`, the fake then replies SSE).

## Maintenance

Keep `features/` true as clfl changes: read `/nix/store/*pstack*/skills/maintain-verification-skill/SKILL.md` when a feature is added, renamed or its proof changes.
