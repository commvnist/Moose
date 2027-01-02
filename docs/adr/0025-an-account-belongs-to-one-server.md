---
status: accepted
date: 2027-01-02
decision-makers: project owner
---

# An account belongs to one server

## Context and Problem Statement

Since [record 0002](0002-portable-identity-across-servers.md) one account took part on any number of servers. Its home kept the account; every other server let it in by its key. The app held a connection to each, friends wrote to each other across servers, and an account could move to another home. Servers stand alone since [record 0024](0024-a-server-stands-alone.md). Should an account still reach past its server?

Every way in had to answer for strangers too: who may sign in, who may leave something in an inbox, how much room a stranger takes, how they are kept out of a private server, and who they are once their own server is gone. To hide from a community's server who its guests were, they joined under keys made for it alone, and each name then needed proof of whose it was. A move needed the word of the old home, of every device and of every friend's app.

## Decision Drivers

- D1. Who isn't known to a server gets nothing from it.
- D2. What a person sees of somebody else is true without their having to check it.
- D3. The code stays small enough that one person can know it.
- D4. People can use several servers.

## Considered Options

1. One account on all servers, as before.
2. One account, which can't move, but takes part elsewhere.
3. An account belongs to one server.

## Decision Outcome

Option 3.

- **The server signs in nobody without an account on it,** other than a bot that one of its logs names. A suspended or deleted account is nobody. Every endpoint that takes a person's word asks this.
- **A friend request, an answer and an invite need an account here on both sides.**
- **An account doesn't move.** A server takes no document that names another server.
- **The app knows one server:** the one its page is from. An invite of another server opens that server beside it, with an account of its own. The desktop and Android apps list such servers.
- **Nobody joins under a member key.** What read them is gone too ([record 0028](0028-a-member-is-who-the-log-names.md)).

### Consequences

- Good: one answer to who somebody is, given by the server they are on.
- Good: one connection, and no state of other servers on a device.
- Good: strangers reach a server's front page and its invites, and no more.
- Bad: who uses three servers has three passwords and three recovery keys.
- Bad: two people without a server in common can't write to each other.
- Bad: a server that is gone takes its accounts along. Its backup is what outlives it.
- Bad: a server sees which of its accounts are in its community, where a guest's key told it nothing.

Option 2 would have kept strangers at every door, which is most of the cost.

### Confirmation

- `crates/server/tests` try each way in as somebody without an account, with a suspended one and with a deleted one.
- `web/tests/onboarding.spec.ts` opens another server's invite from the app.
