# Changelog

## 0.1.0 - unreleased

First public release.

- Say what you want done in your own words; clfl reads the server's tool list, schemas and scopes at run time and matches your words to an operation, with typos and near spellings (form match), or the exact API form (`clfl GET /zones`).
- Reads run at once and say how they were read. `clfl no` corrects a reading and is remembered.
- Writes are plans: shown with the state now and after, the scope they need and their undo where clfl can read the old state. A write runs only on a consent click at the server, for that plan only, and the write scope is revoked when the plan ends (decision 0012). Standing write scopes only by name: `clfl login dns.write for 2h`.
- OAuth login with dynamic client registration and PKCE, in the browser or by pasting the address you land on. Scopes are asked for when a read first needs them.
- Optional local models through gpud (meaning shortlist, ordering of choices, argument filling). Absent, clfl says which stage it skipped.
- JSON replies with stable codes and a `next` field on a pipe; documented exit codes.
- A write's scope is known before anything is sent: from the server's own scope list (the write scope whose subject words name the operation) or from the lens, so the consent comes first and the server never sees a write you have not clicked for. A refusal from the server stays the backstop for an operation no scope names, and teaches clfl its scope.
- A short record name (`name=lifeq-demo`) is read under its zone, so the plan finds the old value and shows its undo.
- The gpud client crates (spirivia-infer-client, spirivia-ipc, spirivia-paths) are pinned at gpud 4858626, where they are MIT: no AGPL crate is in clfl's dependency graph.
- `clfl --version`; macOS opens the login with `open`.
- Static x86_64-linux binary (`nix build .#static`).
