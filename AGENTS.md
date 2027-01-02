# Guidance for agents

## Development

[README.md](README.md) says what Moose is, [docs/testing.md](docs/testing.md)
how to test a change, [docs/releases.md](docs/releases.md) how a release is
made. Designs are in `docs/design`, decisions in `docs/adr`.

### Layout

| Path | What it is |
|---|---|
| `crates/proto` | Wire and saved-state messages (`.proto`) |
| `crates/crypto` | Keys, signed envelopes, sealed boxes, anonymous tokens |
| `crates/identity` | Identity documents, addresses, devices, vault and recovery; an account as a chain of signed steps (`chain.rs`) |
| `crates/log` | The signed log and its replay, permissions, public limits; server and apps both apply it |
| `crates/mls-wire` | Reading and checking MLS messages, with no group state |
| `crates/e2ee` | Device and group encryption state, for apps alone |
| `crates/core` | Passes on `crypto`, `identity`, `log`, `mls-wire` and `e2ee` under one name, for the apps; not for the server |
| `crates/client` | The client engine: one device's connection, with no I/O of its own |
| `crates/wasm` | The engine for the web app |
| `crates/server` | `moosed`; migrations in `crates/server/migrations` |
| `crates/bot`, `sdk/bot` | The bot program and its JavaScript wrapper |
| `crates/host` | `moose-host`, the program for whoever runs a server, which they type as `moose`: installs, updates, backs up, restores. `deploy/install.sh` only fetches it. It uses none of the other crates |
| `web` | The web app: the page, and `src/worker.ts`, which holds the keys and runs the engine |
| `desktop`, `android` | The Electron and Android apps around the web app |
| `deploy`, `scripts` | Install and update, checks and release scripts |
| `fuzz` | Changed input for what reads other people's data; its own lock file |

The server must not depend on `moose-client`, `moose-e2ee` or `moose-core`,
other than in its tests.

In the engine each module (`client/src/history`, `outbox`, `groups` and so on)
owns its state and never names `Engine`. What several modules do together is
written in `client/src/engine`. `restoring` is the one exception, and there is
no common module trait, both on purpose:
[record 0021](docs/adr/0021-the-engine-and-its-modules.md) says why, and how
the worker and the server are divided. `scripts/check.sh borders` checks these
borders, and `rust` runs it first.

In `crates/host` only `machine` touches files, starts programs or reads the
clock. A command that changes something is tested by a walk (`src/walk.rs`): it
is broken at every step in every way ([docs/testing.md](docs/testing.md)). `scripts/host-build.sh` builds the program
as one static file.

### Set up

Rust 1.97 with `rustfmt`, `clippy` and the `wasm32-unknown-unknown` target,
`wasm-bindgen-cli` at the version `Cargo.lock` pins, Node 22 (24 for the
Android app), `psql`, and Docker for the databases and the call server. In
`web`, once: `npm ci --ignore-scripts` and `npx playwright install chromium`.

### Commands

| When | Command |
|---|---|
| Writing Rust | `cargo check -p <crate>` |
| Some Rust tests | `node scripts/rust-tests.mjs <words in the test's name>` |
| Seeing if a test is unsteady | `node scripts/rust-tests.mjs --repeat 20 <name>` |
| After moving code between modules or crates | `scripts/check.sh borders` |
| Web types and rules | `cd web && npm run wasm && npm run check` |
| One browser test file | `cd web && npx playwright test <file>` |
| Before a merge | `scripts/check.sh rust web` |
| Everything, as for a release | `scripts/check.sh` |

Tests by hand need the databases first: `eval "$(sh scripts/test-db.sh)"`.
A browser test also needs the server, the bot and the app built
(`cargo build -p moose-server -p moose-bot`, `npm run build` in `web`).
The call and private-mode tests need `MOOSE_TEST_LIVEKIT` and
`MOOSE_TEST_CADDY` to name those programs; `scripts/check.sh` fetches them
into `target/`.

A change under `deploy/`, `android/` or `desktop/` also needs
`scripts/check.sh install`, `android` or `desktop`. A change in what reads
other people's data (`crates/proto`, `crates/crypto`, `crates/identity`,
`crates/log`, `crates/mls-wire`, `crates/e2ee`, `crates/host/src/release`) needs
`fuzz`, and a changed lock file needs `advisories`.

`rust-tests.mjs` ends with 1 for a failed test and 2 for a machine fault.
`UNSTEADY` means a test passed only on a second try: find out why.

### Things to know

- **Saved data and the protocol.** Fields are added, never renumbered or
  reused. Names that are stored or signed can't change; `npm run check` fails
  when one that `web/scripts/kept.mjs` lists does.
- **Migrations.** Add a new one. Never edit one that has been released.
- **Server and apps replay the same log.** A rule changed in `crates/log`
  changes what both accept.
- **A release's `Cargo.lock`** is copied to `fuzz/` (see docs/releases.md).
- **Changelog.** What a user or an operator would notice goes under
  `[Unreleased]`, in their words.
- **Docs** that a change makes untrue change with it.
- **Commits** are `type(scope): what changed` (`fix(web): ...`). Keep a move
  of code apart from a change of behaviour.
- **GitHub runs no checks.** Run them yourself before a merge.
- **Tests** wait for what should happen, not for a time, and take ports and
  names at random.

## Issues

Work on Moose is tracked with [Beads](https://github.com/gastownhall/beads)
(`bd`) in a private repository, `commvnist/moose-bd`. Look there for what to
do, and file there what you find and don't fix.

This repository is public and the tracker is not. Put nothing from the
tracker, issue ids included, in this repository: not in code, commits, branch
names, the changelog or pull requests. Weaknesses not yet fixed are filed only
in the tracker ([SECURITY.md](SECURITY.md) is for reports from outside).

If you have no access to `moose-bd`, work without the tracker. Don't start
another one.

### Set up a clone

Do this once per clone; its worktrees share the result. If `bd dolt remote
list` already names `moose-bd`, skip it.

```sh
npm install -g @beads/bd@1.4.2
bd init --stealth --skip-agents --prefix moose \
  --remote git+https://github.com/commvnist/moose-bd.git
bd sync
```

- Where GitHub is reached by SSH, the remote is
  `git+ssh://git@github.com/commvnist/moose-bd.git`.
- `--stealth` keeps Beads' files out of git, so `git status` shows nothing new.
- Don't run `bd setup`: it writes to files that are tracked here.
- Keep to version 1.4.2. A newer one changes the tracker's format for every
  machine, so the maintainer decides when to upgrade.
- If `bd sync` fails with `no branches found in remote`, nobody has filled the
  tracker yet. Run `bd dolt push` once, then `bd sync`.
- If `bd init` can't reach the remote, delete the `.beads` folder it left. Don't
  run it again without `--remote`: that makes a separate, empty tracker.

### Work on an issue

Choose a name for yourself that no other agent has, such as `agent-7f3a`, and
give it as `--actor` each time you claim, update or close. Without it you go by
the git user name, which other agents share, and `bd` then lets two of you
claim one issue.

1. `bd sync`, then `bd ready` lists what nothing blocks. `bd show <id>` shows
   one in full.
2. Claim it and share the claim at once, before you start:

   ```sh
   bd update <id> --claim --actor <you>
   bd sync
   ```

   If the claim is refused, someone has it: take another. If `bd sync` says
   `auto-merged issue <id>`, someone on another machine may have claimed it
   first, and your claim has replaced theirs. `bd history <id> --json` shows
   each assignee, newest first. If another name is there from just before
   yours, give the issue back, then take another:

   ```sh
   bd update <id> --assignee <them> --if-assignee <you> --actor <you>
   bd sync
   ```

3. File what you come across and leave for later, and link what has to wait:

   ```sh
   bd create "Title" --description "What is wrong, where, and how to see it" --type bug --priority 2
   bd dep add <id> <the id it waits for>
   ```

   Priorities go from 0, most urgent, to 4. Search first (`bd search <words>`),
   so that nothing is filed twice.
4. When the work is done and `scripts/check.sh` passes, close it and share that:

   ```sh
   bd close <id> --reason "What was done" --actor <you>
   bd sync
   ```

   If you stop before then, note where you got to and release it instead:

   ```sh
   bd update <id> --append-notes "What is done and what is left" --actor <you>
   bd unclaim <id> --actor <you>
   bd sync
   ```

Others see your changes only after `bd sync`. If it exits with 3, run it again.
With 2 or 4, stop and tell the maintainer what it printed; don't force
anything or make the tracker anew. Some cloud sessions can read the
tracker but not push to it: there, tell the maintainer what you would have
filed, claimed or closed.

`bd prime` lists the other commands. Where it differs from this page, follow
this page.
