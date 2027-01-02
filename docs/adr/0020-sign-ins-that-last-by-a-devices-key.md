---
status: accepted
date: 2026-12-25
decision-makers: project owner
---

# Sign-ins that last by a device's key

> **Accounts are chains of steps since 0.19.0.** A sign-in is a device's alone: it signs a challenge with its own key, and the server lets in only one that the account's chain lists ([record 0030](0030-an-account-is-a-chain-of-steps.md)). A device that was removed knows nothing that brings it back. What follows on documents and on sessions that showed no key is how it was.

> **Renewals since 0.19.0.** A new password needs the one before or the recovery key. None counts after a wait, and no device alone asks for one. Removing a device, a new password, a new recovery key and a sign-in by the recovery key each renew the account in one request (design 0001, "Renewing an account"). What follows on a new password without the old one is how it was.

> **Passkeys removed since 0.19.0.** Passkeys are gone, in the apps and in Settings. Where this record asks for the password, a passkey or the recovery key, it is the password or the recovery key. What follows on passkeys is how it was.

## Context and Problem Statement

A sign-in ended after 90 days, however much the device was used, and the person had to type a password they had long forgotten. Whoever had forgotten it, with a device still signed in, had only the recovery key left. How long should a sign-in last, and what may it do by itself?

## Decision Drivers

- D1. A copied token ends soon, and gets nobody anything that lasts longer.
- D2. A device in use is never signed out without a reason.
- D3. Someone who forgot their password and still has a device has a way on. A thief with that device doesn't gain by it.
- D4. An account still needs only a name and a password.

## Considered Options

1. A token of 30 days, renewed by a fresh signature of the device's key.
2. Longer tokens.
3. A second, longer-lived token that renews the first.
4. Every request signed by the device.

## Decision Outcome

Option 1. Options 2 and 3 only move the thing worth copying. Option 4 changes every request and every app at once, and gains little over a token that ends at the next renewal.

- **The sign-in's row is the right to come back.** It lasts 180 days after the last use. Everything that removes a device deletes it, so nothing else has to be asked whether a device may renew.
- **What a sign-in alone can't do:** link a device, ask for a new password, sign its device out for good, move the account, or change its passkeys. The first three need the device's signature; the last two also need a way into the account: the password, a passkey or the recovery key.
- **A new password without the old one** counts after three days. Every device is told, and any of them, or any way in, stops it. A device under 30 days on the account can't ask, nor can any for 30 days after one was removed. A thief so can't add a device to ask with, nor remove those that would object.
- **Moving without a way in** isn't offered: the person sets a new password first, by the same three days.
- **An account code goes with each password** (added later). OPAQUE takes both, so what the server keeps can't be used to guess a weak password. The code is random (75 bits), new with every password, and lies beside the password's wrap of the vault key, sealed by that key: every device of the account has it, and server and thief of a backup don't. It is typed only where somebody signs in by password without another device.
- **Passkeys in the apps:** the app hands over to the browser, where the server's own page uses the passkey and signs the app in, as linking a device does. A passkey is bound to that page's domain (record 0001, item 9).

### Consequences

- Good: a device in use stays signed in. Whoever wants to be asked for the password every 90 days can choose that.
- Good: a copied token is dead at the device's next renewal, after a week or so of use, and after 30 days in any case.
- Bad: a device that was copied whole, with its key, stays signed in until it is removed.
- Bad: a thief who holds a person's only device unlocked for a few minutes can ask for a password that counts after three days, and give the device back. The device says so from the first hour until it is cancelled, and is told as every other when it counts. Somebody who doesn't look at it in those three days loses the account.
- Bad: any device signed in can hold a new password off for ever, and so can one that was removed: it still knows the account's identity key, so it can bring documents that start the 30 days again, or list a new device that objects to the next request. Only new keys end that, and they need the recovery key. Taking no notice of such documents would let a thief first leave out the devices that would object.
- Bad: a move made with an app up to 0.15.2 stops halfway at a newer server: the new home has the account, the old one doesn't pass it on. The updated app says so and finishes it with a way in.
- Bad: an app up to 0.15.2 can't link a device at a newer server, and signs in again every 30 days until it is updated.

### Confirmation

- Server tests: a token alone gets no other and lasts no longer; a copied one is dead at the renewal and after 30 days; a device in use is signed in after 200 days; one taken off by any route isn't renewed; a waiting password is dropped by every way in and every device; a database of 0.15.2 carries over.
- Browser tests: the renewal, with two tabs; the choice of 90 days; a forgotten password from both devices' side; passkeys in Settings; an app signed in by a browser's passkey.
