---
status: accepted
date: 2027-01-02
decision-makers: project owner
---

# A member is who the log names

## Context and Problem Statement

Under [record 0006](0006-reducing-what-servers-can-see.md) a person from another server joined a community under a key made for it alone. The log named that key and no person. Who was behind it stood in a profile inside each of their messages, and a commitment in the log tied the key to one identity. Since [record 0025](0025-an-account-belongs-to-one-server.md) nobody makes such a key. Should the apps still read those there are?

## Decision Drivers

- D1. Who wrote something is certain, or isn't shown as if it were.
- D2. Every device gives the same person the same name.
- D3. The code stays small enough that one person can know it.

## Considered Options

1. Read member keys, make none.
2. Pass over what they left in a log, and show such members without a name.
3. Take them out whole.

## Decision Outcome

Option 3. No released version has to be read before 1.0, and options 1 and 2 keep a second answer to who somebody is.

- **The log alone says who a member is:** the account whose steps it holds, with the one name they have there, sealed for its members.
- **A message carries no profile.** Its sealed body keeps the room the profile had, so that a short text, a reaction and a longer text are still of one size.
- **The numbers of the fields and of the entry are reserved.** A log that holds such an entry is refused like one with any unknown change.
- **Somebody without a name** is "someone unnamed". Where two look the same, the start of their accounts' ids tells them apart.
- **A friend is followed to a new key** where the community's log says that the key changed and their recovery key signed for it.

### Consequences

- Good: a name needs no proof of its own, no doubt beside it and no second look once more messages are read.
- Good: names, mentions and search ask one place.
- Bad: a community with members from another server can't be opened any more. It has to be founded anew.

### Confirmation

- Engine tests: who somebody is called, before and after a change of name, after they left, and for bots; every text of ordinary length is sealed to one size.
- Log tests: an entry of a reserved kind is refused.
