# clfl

Say what you want done on your Cloudflare account, in your own words. clfl works out which call that is, shows you how it read you, runs reads at once and holds every write until you click Authorize on Cloudflare's own page.

```
$ clfl dns recrods skyisnt.blu
reading: list_dns_records {"zone": "skyisnt.blue"}  ("recrods" read as records (form 0.96); "skyisnt.blu" read as skyisnt.blue (form 0.98))
NAME                     TYPE   CONTENT
lifeq-demo.skyisnt.blue  CNAME  canned.skyisnt.blue
```

## Install

Linux. The release binary is static (x86_64); on aarch64, build it with Nix or cargo (not tested there yet).

```sh
# with Nix
nix run github:gui-wf/clfl -- help
nix profile install github:gui-wf/clfl

# with Rust 1.88 or newer
cargo install --git https://github.com/gui-wf/clfl clfl

# or the static binary from the release page
curl -LO https://github.com/gui-wf/clfl/releases/download/v0.1.0/clfl-0.1.0-x86_64-linux
chmod +x clfl-0.1.0-x86_64-linux && mv clfl-0.1.0-x86_64-linux ~/.local/bin/clfl
```

macOS: `cargo install` should build and run, and the login opens your browser with `open`. I have not tested it on a Mac yet. The local models below are Linux only.

## Log in

```sh
clfl login
clfl whoami
```

`clfl login` opens Cloudflare's login page in your browser. You pick the account and click Authorize. There is no API token to make. With no browser (ssh, a container), clfl prints the address; open it anywhere and paste back the address you land on.

The login starts small. When a read needs a scope you have not given yet (`zone.read` to list zones, `dns.read` for records), clfl asks for that one, once, and keeps it. To give them up front: `clfl login zone.read dns.read`.

## Three asks

A typo:

```sh
clfl dns recrods skyisnt.blu
```

clfl reads "recrods" as records and "skyisnt.blu" as your zone skyisnt.blue, says so, and runs the read. Reads just run, and each one says how your words were read. If it read you wrong, `clfl no <what you meant>` and it remembers.

Another word for the same thing:

```sh
clfl what domains do I have
```

This one needs the local models (below). With them, clfl reads it as `list_zones` and asks you to confirm, because a match by meaning is a suggestion, never a run. Without them it says it found nothing by words or spelling and lists the nearest operations, so `clfl list zones` is the way in.

A write:

```sh
clfl update dns record zone=skyisnt.blue name=lifeq-demo.skyisnt.blue type=CNAME content=lifeq.pages.dev
```

```
plan pfbef  (write: proposed, not run)
  update_dns_record {"content": "lifeq.pages.dev", "name": "lifeq-demo.skyisnt.blue", "type": "CNAME", "zone": "skyisnt.blue"}
  needs: dns.write - one click in the browser, for this plan only
  undo:  clfl run pfbef undo  (update_dns_record {"content": "canned.skyisnt.blue", ...})
run it? [y/N]
```

Nothing is sent yet. A yes opens Cloudflare's consent page for `dns.write`, for this plan only. The write runs after your click there, and clfl gives the scope back as soon as it ends. Add `dry` to any ask to see the plan and send nothing at all.

## Local models (optional)

Without them clfl matches the server's own words, with typos and near spellings, and the exact API form (`clfl GET /zones`). That covers most of what I type.

With them clfl also suggests by meaning ("domains" for zones, "entries" for records), lets a small model order the choices it asks you about, and offers to fill an argument you left out. What a model finds is always shown and asked, never run on its own. They run on your own machine through gpud ([github.com/gui-wf/gpud](https://github.com/gui-wf/gpud)), a local inference daemon on Vulkan, never in the cloud. clfl finds it on its socket (`$SPIRIVIA_GPU_SOCKET`, else `$XDG_RUNTIME_DIR/spirivia/gpu.sock`) and uses it when it is there. When it is not, a reply that could have used it says "did not try meaning (no engine)", and nothing else changes. `engine=off` turns it off for one ask.

To get it, build gpud (`nix build github:gui-wf/gpud#gpud`), point its config at the model weights and run `spirivia-gpud --config gpud.json`, or as a systemd user socket (see gpud's README). clfl uses `granite-4.2-3b` and gpud's text embedder. You need a GPU with a Vulkan 1.3 driver.

## Who can run a write

At your own user, clfl cannot tell you from an agent working for you. Both can type `yes`, both can read the files clfl keeps. Only Cloudflare can tell, because it shows the consent page to you, in your browser. So a write runs only on a click there, for one plan, and the write scope is revoked when that plan ends. The login clfl keeps on disk holds read scopes only, so whatever reads that file can read, not write. An agent that types `clfl run <plan> yes` gets the plan and the consent link to show you. For a batch or automation, name a write scope yourself, for as long as you want it: `clfl login dns.write for 2h`. The full reasoning is in [decision 0012](docs/decisions/0012-write-approval-authority.md).

## For agents

On a pipe clfl answers in JSON, one document per reply, with stable codes and a `next` field with the command that moves forward. Exit codes: 0 done, 2 no match (see `near`), 3 needs consent, 4 refused by the server, 5 network, 10 question pending, 11 plan proposed and not run. `clfl help` has the rest.

## Not tied to Cloudflare

clfl reads the server's tool list, schemas and scopes each time it runs. When Cloudflare adds or removes a tool, clfl follows. Cloudflare is only the default address: `clfl server <url>` points it at any MCP server with OAuth, and the same loop applies.

## Why

I wanted to change a DNS record from a terminal, and from an agent, without making an API token by hand. Cloudflare runs an MCP server with one-click OAuth, which covers the credential. It does not cover the other half: knowing which of about 3800 operations you mean. People do not type operation ids. They misspell the zone, call a record an "entry", try something and see what breaks. Agents do the same, only faster. I believe a tool should take that as its normal input, not as an error.

## Read more

- [docs/principles.md](docs/principles.md) - the few ideas the design grows from
- [docs/design.md](docs/design.md) - architecture, module map, eval harness
- [docs/decisions/](docs/decisions/) - what was chosen, what was rejected, and why
- [docs/open.md](docs/open.md) - what is still unknown
- [docs/design/deviations.md](docs/design/deviations.md) - where the build differs from the design
- [CHANGELOG.md](CHANGELOG.md)

(MIT. Guilherme Fontes.)
