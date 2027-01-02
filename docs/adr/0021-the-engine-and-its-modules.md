---
status: accepted
date: 2027-01-01
decision-makers: project owner
---

# The engine and its modules

## Context and Problem Statement

The client engine (`crates/client`), the web app's worker and the server had each grown into one large whole in which any function could read and change anything. What a change touched could only be found out by reading everything. An earlier attempt gave each part of the engine a file and a "Host", an object through which it reached the engine. That moved the code but not the border: a Host is the whole engine under another name, and while a part ran its state was taken out of the engine, so that whoever looked for it meanwhile found it empty. Two faults came from that.

How are these three cut into parts, so that a part can be read, changed and tested by itself, without changing what the apps and servers do?

## Decision Drivers

- D1. What a function may read and change shows in its signature.
- D2. The compiler holds the borders. A script does so only where the compiler can't.
- D3. The order of requests, events and database statements stays as it is: peers, servers and saved state count on it.
- D4. No noticeable cost in speed or download size.

## Considered Options

1. Each module owns its state and knows nothing of the engine. The engine writes what several do together.
2. Keep the Hosts and finish wrapping everything in them.
3. Modules give back a list of effects, which the engine carries out afterwards.
4. One common trait for all modules.
5. A crate for each module.

## Decision Outcome

Option 1.

**In the engine**

- **A module owns its state,** in a struct with private fields. Its methods take values, an `Around` (shared references to what this module may see of the others) and `&mut Out`. They never name `Engine`.
- **`engine/` holds all modules and is the only place that knows more than one.** What crosses modules is written there, top to bottom. `<module>_parts()` is the one place that says what a module may see.
- **Where something else has to happen next,** a method says so in its answer (`Start::Now`, `Then::Look`), and the engine does it. The answer's type is `#[must_use]`, so that it can't be passed over.
- **`Out` is written to at once:** requests, events and what to save keep the order in which the code runs.
- **A function that touches one module only belongs in that module,** not in `engine/`.
- **Keys, the device and the channel on screen** stay in the engine, as they belong to no module. `Replay`, the log and what replaying it gave, is a field of its own beside `History`, because nearly every module reads the community.

**In the worker:** plain modules with their own private state and no classes. Imports go one way. What a feature has to ask of `worker.ts` goes through the one typed object in `worker/hub.ts`.

**In the server:** one program. Each table is written by one service, and others call its owner inside their own transaction.

### The exception: restoring

`restoring` decides what happens after a server went back to an older state: what its log lacks by what this device knows, what the person is told of it, what is given back, and how the owner starts over from there ([record 0026](0026-one-person-says-how-a-restored-log-goes-on.md)). It keeps its Host. Many of its methods can change the engine or hand control to it in the middle, and its loops read other modules between their own changes. One of its files was converted as a trial, the easiest, and was given up: it needed seven calls through bridges, became no shorter, and only one thing in it read clearly better. Converted, most of it would move into `engine/` as it is, in code where a wrong order loses messages. What replaces the whole engine when a log gives way to another was never a module's work, and lies in `engine/new_line.rs`.

> Since 0.19.0 a conversation has one history, its server's ([record 0024](0024-a-server-stands-alone.md)). Until then this module was called `divergence` and also dealt with the second history that a failover between servers could leave. That part is gone.

### Why not the others

- **Option 2** leaves the border to good will, and each call gets one more wrapper.
- **Option 3** was begun and dropped. Many steps need the outcome of the one before, and carrying effects out later changes their order in ways nobody sees.
- **Option 4:** the modules have too little in common for a trait to say anything.
- **Option 5** would make much of the engine public, and all modules would have to move at once. It stays possible, as the modules no longer name `Engine`.

### Consequences

- Good: a module's rules can be tested without an engine.
- Good: nothing is taken out while it is used, so nothing looks empty to anyone.
- Bad: a sequence that was one function is now often two or three, and reading it takes a look in two files.
- Bad: `engine/` stays the largest part, as the protocol itself crosses modules.
- Bad: `restoring` is an exception that a reader has to know of.

### Confirmation

`scripts/check.sh borders`, which `rust` runs first, and `npm run check` in `web`:

| Script | It fails when |
|---|---|
| `engine-borders.mjs` | a module of the engine names `Engine` |
| `client-state.mjs` | a field of the saved state is added or changed without saying so |
| `crate-dependencies.mjs`, `server-dependencies.mjs`, `log-no-openmls.mjs` | a crate uses one it must not |
| `table-writers.mjs` | a service writes another's table |
| `host-borders.mjs` | the operator's program (`crates/host`) touches the machine outside of its module `machine`, or starts a shell |
| `web/scripts/imports.mjs` | the worker and the page import each other, or a new circle of imports appears |

Left as they are on purpose: `deploy/install.sh`, which has to be one signed file (since January 2027 it only fetches and starts `moose-host`, and `crates/host` does its work); `crates/wasm`, which only translates; erasing an account, which has to write several services' tables in one transaction.
