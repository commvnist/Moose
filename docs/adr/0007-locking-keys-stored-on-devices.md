---
status: accepted
date: 2026-12-15
decision-makers: Nick (project owner; chose the recommendation on 2026-12-15)
---

# Locking the keys stored on devices

> **Passkeys removed since 0.19.0.** A passkey locks no device any more. A PIN or password does, and on Android a finger or face beside it. What follows on passkeys is how it was.

## Context and Problem Statement

Every client (the website, the desktop app and the Android app, which all run the same web app) keeps the account's device state in IndexedDB: the identity seed and document, the device key, every engine's MLS state and epoch keys, the vault key, the account session token, an unsaved recovery key, and every message the device received (`web/src/store.ts`). All of it is sealed with AES-GCM under one key that the browser generated as non-extractable and keeps in the same database.

That key stops page scripts from exporting it, but the browser keeps it in the profile on disk, protected only by the operating system account. Anyone who copies the profile from an unlocked computer, or malware running as the user, can open everything: impersonate the device, read every message it kept, and read new messages until the device is removed and keys are changed. Record 0001 (item 4) planned to wrap the key with Electron's `safeStorage` and the Android Keystore, which would need code per platform and would leave the website unprotected.

The owner chose on 2026-12-15 to protect stored keys the same way on every platform: unlock with a passkey's PRF output where the browser gives one, with a PIN or passphrase as the fallback, and an optional setting that makes the home server's help necessary to unlock, so that removing a lost device from the account makes its copied data useless.

The choice fixes the format of every device's stored data and adds a server contract that devices depend on to open their own data, so it is expensive to reverse.

## Decision Drivers

1. **A copied profile opens nothing** without something the attacker lacks (owner's request, 2026-12-15).
2. **The same code on web, desktop and Android** (owner's request: "platform agnostic").
3. **Guessing is impractical,** even for a short PIN, where the owner turns on the server's help.
4. **Removal reaches copies taken earlier** where the server's help is on (the "remote wipe" of the owner's choice).
5. **Nothing is lost by turning a lock on or off,** an interrupted change included; data that can no longer be opened is said so, with a way to sign in again.
6. **Easy:** off by default, one step to turn on, one prompt or PIN at launch (owner's rule: ease of use is key).
7. **Reuse when well supported and not weakening security** (owner's rule, 2026-12-09): WebCrypto, the Argon2 the core already uses, the WebAuthn PRF code the vault already uses.

## Considered Options

1. **Do nothing.** Fails driver 1.
2. **Platform key stores** (record 0001's plan): `safeStorage` (Keychain, DPAPI, libsecret) on desktop, Keystore on Android, nothing on the web. Meets driver 1 on two platforms only, fails driver 2, and needs a native bridge per platform; does nothing for driver 4.
3. **A key-encryption key from the user, the server's share optional** (chosen). The storage key is a random key wrapped under each way the user unlocks (a passkey's PRF output, a PIN or passphrase through Argon2id). With the server's help on, each wrap is sealed again under a share the home releases only to an unlock proof, after at most 10 wrong tries, and never for a removed device.
4. **The server's share alone,** no PIN or passkey. Meets driver 4 but not driver 1: a copy taken before removal opens at once.

Option 3 wins on drivers 1 to 6. Option 2 would also guard against a profile copied from a machine that is off, without asking the user anything, but only on two of three platforms; it stays possible later as one more way to unlock.

## Decision Outcome

Option 3. The device keeps a random 256-bit storage key, held only wrapped: once under each way to unlock it (a passkey, a PIN, or both), and, where the server's help is on, again under a 256-bit share the home keeps for this device. The format, the server contract, and what happens when the share is gone are in `docs/design/0003-device-lock.md`.

### Consequences

- Good: a copy of the profile can't be opened without the passkey or the PIN, once traces of the old key are gone from the files, which can take a while after the change; with the server's help on, a PIN can be guessed only 10 times between settings of the lock (a right unlock doesn't reset the count), and a removed device's copies never open (amended 2026-12-21: unless the device was on the account before the one that removed it, which only signs it out); an owner's own wrong tries add up too, so from the 5th the app warns and offers to set the lock again, which resets the count.
- Good: one code path on every platform.
- Bad: with the server's help on, the app can't open its data, including its kept messages, while the home is out of reach. Record 0005 item 9 (history readable with every server out of reach) holds only with the setting off, as the setting says.
- Bad: a forgotten PIN, a lost passkey with no PIN beside it, or 10 wrong tries leave the device's data unopenable; the account comes back by signing in again, but messages kept only on that device are gone, as is a recovery key not yet saved.
- Neutral: while the app is open the storage key is in the worker's memory, as now. The lock guards data at rest, not a running app.

## More Information

Supersedes the at-rest part of record 0001's item 4 (`safeStorage` and Keystore wraps), as it was planned there.

Since then:

- 0.10 added the system's key store as one more way to unlock, on Android and Linux, beside the ways above (option 2 as an addition; docs/design/0003-device-lock.md, "The system's key store").
- 0.11 clears traces of the old key on computers: the desktop app has the files written anew at the next two starts after the change, where there is room. On Android and in browsers they can still stay for a while.
- 0.11 says after a move of home that the lock stayed behind, and offers to set it again.
