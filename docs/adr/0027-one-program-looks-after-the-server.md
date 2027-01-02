---
status: accepted
date: 2027-01-02
decision-makers: project owner
---

# One program looks after the server

## Context and Problem Statement

Whoever runs a server typed `sudo moose`, and behind it was the install script: one long shell script for installing, updating, backing up, restoring and all else. It was the part of Moose that can lose everything at once, and it was hard to show what happens when the power goes between two of its lines. Backups were made once a night, and encrypted only where somebody had asked for it. How does a server get through every break, in the hands of somebody who isn't a programmer?

## Decision Drivers

- D1. No change leaves a server that neither runs nor comes back by itself, wherever it is cut off.
- D2. Little is lost when a machine is lost, and whoever finds a backup learns as little as can be from it.
- D3. Every step can be tested, in each way it can break.
- D4. What runs as root before a signature was checked is short enough to read.

## Considered Options

1. Keep the script and add tests.
2. One program in Rust that does everything, and a small script that only fetches it.

And for servers that the script installed:

- A. The program takes them over as they are.
- B. They are installed anew.

## Decision Outcome

Options 2 and B.

- **One program.** `moose-host` is one static file. It needs Docker and systemd. `install.sh` checks the release's signature, takes the program from it and starts it. It comes with each release, never goes back to an older one, and does everything that `sudo moose` does.
- **One journal of each change.** An install, an update, going back, a setting and a restore are the same kind of change: a new folder with files, settings and image, and where needed a copy of the database. Before each step the program writes down where it is. So the run of each minute knows after any break what was under way, and ends it or takes it back. There is one journal and one lock, and no way of its own for each command.
- **Backups are always encrypted,** each hour, for a key that the server shows at the install and doesn't keep. The install goes on only once the key was pasted back. Nothing turns the encryption off.
- **No carrying over of older servers.** The program doesn't know how the script laid out its files. Where it finds them it says so and changes nothing.

### Consequences

- Good: each command is broken at every step in every way, in a made-up machine.
- Good: about an hour is lost at most with a machine whose backups are copied elsewhere, as they are made and copied each hour.
- Good: a new version is tried on a copy of the database, so going back loses nothing.
- Bad: who loses the key has backups that nobody can open. The program says so before anything starts, and lets them try the key or make a new one while the server runs.
- Bad: machines without systemd, and with Docker before version 25, are left out.
- Bad: an update needs room for the database twice.
- Bad: a server that the script installed has to be installed anew.

Option 1 would have kept a language in which a forgotten quote or exit code is no error, and that can't be run on a made-up machine. Option A would have been a second way to read everything, for few servers, and the one tested least.

### Confirmation

- The walks in `crates/host` (`src/walk.rs`).
- `scripts/install-test.sh`: real servers, also with the power cut in an update, a damaged database and a full disk.
- `scripts/host-borders.mjs`: only `machine` touches files, starts programs and reads the clock.
