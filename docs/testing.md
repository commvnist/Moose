# Testing a change

Two questions, two answers: *is what I just wrote right?* has to be answered
in seconds, *can this be merged?* in minutes and without gaps.

| When | Run | It covers |
|---|---|---|
| While writing Rust | `cargo check -p <crate>`, then `node scripts/rust-tests.mjs <words>` | the tests whose name holds one of the words |
| While writing the web app | `cd web && npm run check`, then `npx playwright test <file>` | types, texts and rules; that file's tests |
| After moving code between modules or crates | `scripts/check.sh borders` | what may use what, who writes which table, what is saved ([record 0021](adr/0021-the-engine-and-its-modules.md)); a few seconds, and nothing to build |
| For Firefox or Safari | the same with `E2E_ENGINE=firefox` or `webkit` | those tests in that engine, after `npx playwright install` of it; a test left out there says why |
| Before a merge | `scripts/check.sh rust web`, and the other checks for what changed | everything but what the table below names |
| Before a release | `scripts/check.sh` | everything |

| Changed | Also run |
|---|---|
| `deploy/`, `crates/host`, `scripts/install-test.sh` | `scripts/check.sh install` |
| `android/`, or what the app's shell asks of the page | `scripts/check.sh android` |
| `desktop/`, or what its window asks of the page | `scripts/check.sh desktop` |
| what reads other people's data (`crates/proto`, `crates/crypto`, `crates/identity`, `crates/log`, `crates/mls-wire`, `crates/e2ee`, `crates/host/src/release`) | `scripts/check.sh fuzz` |
| a lock file | `scripts/check.sh advisories` |
| what builds the apps (`scripts/release-apps.sh`, `desktop/electron-builder.yml`, `build.gradle`), or a new Electron, electron-builder or Android Gradle plugin | `scripts/apps-twice.sh <commit>`: builds them twice and compares, some ten minutes |

## The Rust tests

`scripts/rust-tests.mjs` builds all test programs and runs each test in a
process of its own, many at once: a server's test mostly waits, for a
heartbeat or a time limit. It runs only what the build just
named, so a test never speaks for older code. Failures come with the lines
that say why and the command that runs the one test again. `--repeat 20` with
a test's name shows whether it fails now and then.

A test that failed is tried once more when the machine is less busy. If it
passes then, the run passes and names it `UNSTEADY`: it waits too short a time,
or the code has a race that shows only under load. Look which before you merge.

It ends with 1 when a test failed and with 2 when the machine did (no build,
no database, a full disk). A 2 says nothing about the code: mend the machine
and run again.

Each test gets a database of its own. `common::fresh_database()` copies one
that was migrated once, instead of running every migration again;
`common::empty_database()` gives one without a schema. The migrated one is
named after the migrations' checksums, so a new migration makes a new one.

## The program for whoever runs a server

`crates/host` changes a server that people use, and can be cut off at any moment.
So its commands are tested by walks (`crates/host/src/walk.rs`), in a machine made
up in memory: files, Docker, systemd, the clock and the terminal are stand-ins
(`machine/made_up`). A walk runs a command once to count its steps. Then it breaks
it at each step in every way: the step fails, the disk is full, somebody presses
Ctrl-C, the program is killed, the power goes. After each it lets the run of each minute do its
work, and looks whether the server is whole, whether anything is left over, and
whether a secret was said. A new command, or a new step of one, needs a walk. They
are Rust tests like the others, and take seconds.

What the stand-ins can't show, `scripts/install-test.sh` does: it makes three
small releases signed with a key of its own, and installs, updates, backs up and
moves real servers with them, on the Docker and the systemd of the machine it runs
on. It is for a machine without a Moose server, as it deletes the one it makes.

| Part | What it does |
|---|---|
| `install` | installs, again, uninstalls, hides the server, changes a setting |
| `update` | updates, goes back, and meets a version that doesn't start |
| `power` | kills everything in the middle of an update, at four places |
| `backup` | puts a backup back, also over a damaged database |
| `move` | exports, deletes everything, imports; also half an export |
| `address` | exports, looks what the closed server says, imports under another name (`scripts/install-test-move.sh` runs it alone) |
| `full-disk` | backs up and changes a setting on a full disk |

`sudo sh scripts/install-test.sh move` runs one part, `scripts/check.sh install`
all of them.

## Measurements

A test that takes minutes, or whose numbers someone has to read, is marked as
ignored and left out of every ordinary run. `scripts/rust-tests.mjs` runs one
when it is given its whole name, and shows what it prints:

| Name | What it measures |
|---|---|
| `a_server_holds_a_thousand_members_with_three_devices_each` | one server process with 3,000 devices connected: signing in, a text reaching the last device, memory, a ban |

## Tests that stay fast

- Wait for what should happen, never for a time. A fixed pause is right only
  where the test shows that something does *not* happen.
- Take every port, name and folder at random. A test that needs one of its
  own can't run beside another.
- Set a server's own waiting times low (`MOOSE_…` variables) instead of
  sitting them out, unless the time itself is what is tested.
- Tests that build on each other (`describe.serial`) run one after another
  however many processors there are. Start from a saved state instead, and
  keep such a chain for the one path that has to be walked whole.
- Run a new test with `--repeat` before it is merged. One that fails now and
  then costs every later run more than it ever finds.
