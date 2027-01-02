---
status: accepted
date: 2027-01-02
decision-makers: project owner
---

# An account is a chain of steps, with two ways in

## Context and Problem Statement

An account was an identity key that all its devices shared, with a signed document that listed them ([record 0002](0002-portable-identity-across-servers.md)). A device that was removed still had that key. It could sign a list with itself on it, or a statement that the account had another key, and apps had to settle who was right by asking servers, comparing what people said and waiting for days ([0016](0016-finding-swapped-keys.md), [0020](0020-sign-ins-that-last-by-a-devices-key.md)).

What does an account have to be, so that whoever stole one of its devices is out for good once the device is removed, also with the server's whole database in hand, and can't take the account or its community while the device is still on it?

## Decision Drivers

- D1. After a removal, everything the device had is worth nothing for what comes later.
- D2. A device alone takes nobody's account and no community.
- D3. Apps and server can check all of it by themselves. Nobody has to be asked or believed.
- D4. One rule, in one place, for everybody.
- D5. A person keeps three things: the password, its account code and the recovery key. Who has none of them and no device has lost the account.

## Considered Options

1. A chain of steps signed by the devices' own keys, where a removal needs the password or the recovery key as well.
2. The shared key and its documents, with a new key at each removal.
3. Any device removes any other, and the first to do so wins.
4. The server keeps the list, and apps believe it.

## Decision Outcome

Option 1. Option 2 gives every friend and log a new key to judge at each removal, and a thief can sign such a change too. With option 3 a thief removes the person. Option 4 lets whoever has the server add a device to everybody.

**The chain** (`crates/identity/src/chain.rs`).

- The account's id is the public half of a key that signs step 0 and is thrown away in the same function. So the id never changes, and nobody can sign for the account but its devices.
- Each later step names the one before by its hash. A device on the account signs it. A new device agrees to come by a signature of its own, so nobody lists a device that isn't theirs.
- No key is used twice. A device that left never comes back as it was.

**The two ways in.** A *way* is a signing key that exists only while the password or the recovery key is typed. Its public half stands in the chain. The password's comes from what OPAQUE gives the app for password and account code together, so the server never has it, and whoever has the server's database would have to guess the code too.

| Done by | What |
|---|---|
| A device alone | It lets another device in, or signs itself out. |
| A device and a way | It removes another device, or sets a new password or recovery key. |
| A new device and a way | It comes onto the account. |

- **Whatever a way is needed for renews the account,** but for letting a new device in. In one step come a new password key, a new account code, a new key for the vault and a new secret. So no removal leaves the old ones in force.
- **A new recovery key** counts at once if the old one signs for it. If only the password does, it waits for 7 days, every device says so, and it is dropped if the device that brought it goes. So a guessed password doesn't shut out who has the recovery key.
- **In a community,** whatever makes somebody its owner, its deputy, or gives them the right to manage the server or its roles, needs the way's signature beside the device's. Every app checks that in the log.

**Two chains of one account.** After a server was put back to a backup, a chain can go on twice. The one that somebody holds stays, unless the other was renewed since they parted and the one held wasn't. So a removal beats what a thief adds to the older chain, and an old password undoes no removal. Where both were renewed, each who holds one stays with it.

**Dates.** The rules know no clock, so whoever takes steps in looks at their dates. Nobody takes one dated more than 5 minutes ahead. The server takes one dated back only for 30 days after it was put back to a backup, as devices then give back what it lost. A step that gains by its date counts there only if the backup can have missed it and somebody else brings it too. Two kinds gain: one signed by a recovery key that has been replaced, and one by which the password brought a new recovery key more than a day before.

**Browsers.** The page in a browser comes from the server each time, and could be made to read the password as it is typed. An app brings its own. So a device says of itself which of the two it is, the lists of devices show it, and the account knows when a browser last came or used a way, until an app renews it. It is the device's own word, for the person to read. No rule goes by it.

### Consequences

- Good: removing a device is one request, and nothing it knew opens, signs or signs in after it.
- Good: nobody's key changes any more. There is nothing to dispute, and a safety number stays.
- Good: a thief with a device on the account, and with the server besides, can't hand the community to anybody while the password is strong.
- Bad: as long as it isn't removed, a stolen device reads what the person reads, lets others in, writes in their name, and kicks or deletes where they may.
- Bad: a stolen device has the account code. With the server's database too, whoever has it can guess a weak password without a limit, and do all that needs it. The recovery key takes the account back from them, but not a community that was handed over meanwhile.
- Bad: who has a stolen device and the password, and comes before the person after the server was put back to before the removal, can renew the account first. The server then stays with them. Apps that knew of the removal don't follow.
- Bad: what a device read before stays read.
- Bad: a chain ends at 256 steps, and the last 64 need a way.

### Confirmation

- `crates/identity/tests/ways_model.rs` tries every order of events up to a size: what the person, a thief, and a server that is honest or in the thief's hands can do. It searches a small copy of the rules, and holds that against the code the apps run. It can't find faults in the cryptography, the apps or timing.
- `crates/server/tests/thief.rs` gives a thief all that a stolen device held, and tries it against a real server: after the removal, with the server's database and keys from before and after, with a weak and with a strong password, while the device is still listed, and after a restore.
- `crates/server/tests/steps.rs`: every way by which a step comes to the server, and its dates.
- `crates/log/src/community/tests/grave.rs`: every kind of entry, and whether it needs the second signature.
