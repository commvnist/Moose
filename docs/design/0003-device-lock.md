# Locking the keys stored on devices

> **Passkeys removed since 0.19.0.** A passkey locks no device any more (R3). A PIN or password does, and on Android a finger or face beside it; each change asks for one of those. What follows on passkeys is how it was.

- Status: approved (2026-12-15, by the owner's "Go with your recommendation", after three review rounds; round 3's last finding fixed as its reviewer recommended)
- Owner: Nick
- Approvers: Nick
- Decision record: docs/adr/0007-locking-keys-stored-on-devices.md (accepted)
- Changes: 2026-12-15 first draft. Same day, after the first review: ways to unlock stack (a passkey and a PIN together), as the chosen recommendation says; the home's failure count no longer resets on a right unlock, only when the lock is set again; S1 split in three; idle lock on by default (1 hour); tests for R6, R8 and moving home. After the second review: a lock change with remote wipe on keeps the old share until the new one is stored at the home and written on the device (a `pending` lock beside the current one, two rows at the home), so a crash between the two never strands the device; R8's erase moves into S1a. After the third review: the home keeps only the rows a device's `PUT` names (`keep`), and the device keeps the ids it still has to delete (`stale`), so no share outlives the device's record of it; the first lock and moving home also go through `pending`. While building S4: `pending` dropped, since `PUT` with `keep` already holds the current share at the home until the device writes the new lock, and a crash before that write leaves the device on the current lock (the new row goes at the next change); remote wipe only with a PIN or passkey (turning the lock off turns it off); offered only on the home's own site, signed in, as the home serves no other origin; an unlock tells only the wrong tries since this device last opened, and offers to set the lock again while the home counts 5 or more; a proof kept for the home is used only for the way it was noted for (by its salt); the moving-home rewrap is not built (see Moving home).

## Problem

Each device keeps its account (identity seed, device key, engine state with every epoch key, vault key, session token, an unsaved recovery key) and every message it received in IndexedDB, sealed under a key the browser keeps beside them (`web/src/store.ts`). The key can't be exported by scripts, but a copy of the browser profile, or malware running as the user, opens everything. This hurts anyone whose computer or phone is copied, stolen while unlocked, or shared.

Signal once shipped: a profile copied from a locked device opens nothing; today it opens everything (reading: by construction, `Store.open` reads the key from the same database).

Non-goals: protecting a running, unlocked app (the key is in the worker's memory, as now); hiding that the browser has a Moose account, or which home it uses; the operating system key stores (record 0001 item 4's plan), added later as one more way to unlock (see "The system's key store"); locking the account on other devices (removal and key changes already do that).

## Requirements and acceptance criteria

R1. **A copy opens nothing.** With a lock on, nothing in the profile opens the account or kept messages without the unlock (owner, 2026-12-15).
- A device with a PIN lock: the IndexedDB databases hold no CryptoKey and no data sealed under a key derived without the PIN.
- One exception, which Settings states as long as it applies: a copy the desktop app made of the storage after a damage or a full disk (`Mended`, see the self-hosting guide) keeps the lock the storage had when it was made, or none. A lock set or changed later doesn't seal it, and removing the device with remote wipe doesn't reach it. The Android app mends the same damages and makes no copy, as nobody could open one there. Where there is such a copy, each step that sets or changes a lock says so and offers to delete it, which happens once the new lock is stored; Settings offers the same at any time. It isn't deleted unasked, as it may hold the only copy of messages.

R2. **A PIN or passphrase lock** on the website, the desktop app and the Android app, with one code path (owner: the PIN fallback, "platform agnostic").
- Turned on in Settings with a PIN of at least 6 digits, or a passphrase of at least 8 characters; on the next start the app asks for it before connecting anywhere; a wrong one says "That PIN isn't right." and nothing opens; the right one shows the account, its servers and its kept messages.

R3. **A passkey lock** where the browser gives a passkey's PRF output, alone or with a PIN beside it as the fallback (owner: "offer 2 where it's supported, with 1 as the fallback ... All three stack together").
- On a browser with PRF, "Passkey" is offered first; on start one passkey prompt unlocks; with a PIN beside it, "Use your PIN instead" opens with the PIN. In the desktop and Android apps only the PIN is offered. A passkey that gives no PRF output is refused at setup with "This passkey can't lock this device. Use a PIN instead."

R4. **Remote wipe** (optional): with it on, unlocking needs the home's share, which the home gives until the device is removed by one that may erase it (record 0001, "The word of a signed-in device"), and after at most 10 wrong PINs never again (owner: option 3, "remote wipe").
- A device so removed, or every other device after a key change, shows on its next start "This device's data can't be opened" and asks for the account's name: only once the home is seen to have that account does it offer to erase the device and sign in again, since after the home was put back to a backup the device may hold the only copy of the account; a copy of its profile taken before the removal opens nothing either.
- The 10th wrong PIN with remote wipe on makes the data unopenable, counted since the lock was last set (a right PIN doesn't reset the count, or a copy's holder would get 9 guesses between each of the owner's unlocks); the 5th and later say how many tries are left, and an unlock after wrong tries says "N wrong tries were made on this device's lock since it was last opened" with the advice to remove the device if those weren't the owner's. While the home's count is 5 or more, every unlock also offers "Set the lock again", which stores a new share whose count starts at 0.

R5. **Nothing is lost by changing the lock.** Turning it on, off, or from one way to another keeps the account and every kept message; a tab closed or a crash part way leaves the device opening as before or as after, never neither (engineering: a device's kept messages may be the only copy, record 0005 item 9).
- 10,000 kept messages, the lock turned on, the page closed mid-way: on reopening, the unlock opens the account and all 10,000.

R6. **Changes need the current unlock.** Turning the lock off, changing the PIN or way, or changing remote wipe asks for the current PIN or passkey first (engineering: an unlocked app left unattended shouldn't give the lock away).

R7. **Idle lock.** The lock applies again after a chosen time without input: 5 minutes, 15 minutes, 1 hour (default) or only when the app closes, but never during a call (owner: "wiped after a period of inactivity"). While locked the app connects nowhere, so calls don't ring and messages wait; the setting says so, which is why the default is an hour rather than minutes.

R8. **A way back for a lost unlock.** A locked device offers "Forgot your PIN?" (or "Lost your passkey?", where no PIN is beside it): it asks for the account's name and, only once the home is seen to have that account, offers to erase this device's data and go to sign-in, after a warning that kept messages, and a recovery key not yet saved, are lost (engineering: driver 5 of record 0007).

R9. **Off stays as today.** With no lock, the app opens with no prompt and its stored data keeps today's format until a lock is first turned on (driver 6).

R10. **Other tabs never write under a replaced key.** A tab open while another turns the lock on reloads (into the unlock screen) rather than writing data the new key can't open.

Qualities:
- Unlock with a PIN takes at most 1.5 s on a desktop browser (target proposed; measured in S1a); a passkey unlock adds only the prompt.
- Argon2id at 64 MiB, 3 passes, 1 lane: each guess costs an attacker that memory and time, which with remote wipe off is the only bar to guessing a 6-digit PIN offline (around 10^6 guesses). The setting text recommends a passphrase or remote wipe.
- The unlock screen meets the same accessibility checks as every screen (axe in the browser tests).

## Options and decision

See record 0007. Drivers: a copy opens nothing; one code path; guessing impractical; removal reaches copies; nothing lost; easy; reuse. Chosen: a random storage key, wrapped under the way the user unlocks (passkey PRF or Argon2id PIN), and with remote wipe on wrapped again under a share the home releases only to an unlock proof. Platform key stores lost on driver 2 (no web) and driver 4; the share alone lost on driver 1.

## Design

### Context

```
page (App.tsx)                         worker (worker.ts)                 home server
  unlock screen ── pin / prf output ──▶ Store.unlock ── open {id, auth} ──▶ device_locks
  Settings › Privacy ────── lockSet ──▶ Store.relock                         (share, auth hash,
  WebAuthn (passkey prompt)                                                   failures, device)
```

The page does the passkey prompt (WebAuthn isn't available in workers) and hands the 32-byte PRF output to the worker. Argon2id runs in the worker, in the WebAssembly core, which already carries the `argon2` crate for OPAQUE.

One lock per device, with one or two ways to unlock it: a passkey, a PIN, or both (the PIN then the fallback). `K` is wrapped once under each way; with remote wipe on, the home keeps one proof per way. Each way's `auth` is also kept in a record sealed under `K`, so a change made after unlocking with one way can store the whole set at the home again.

### Keys

- `K`, the storage key: AES-GCM 256, random. Seals the account record and every kept message, as the current key does. Held in memory non-extractable; made extractable only for the moment a lock change wraps it again, after R6's unlock.
- The way's secret `w`: for a PIN, Argon2id(PIN, salt 16 random bytes, 64 MiB, 3 passes, 1 lane) → 32 bytes; for a passkey, its PRF output for a salt of 32 random bytes kept with the lock (never the vault's fixed salt, so the two outputs differ); for no lock (after one was turned off), none (see `device` below).
- From `w`, by HKDF-SHA256 with no salt: `kek = HKDF(w, "moose.v1 device-lock kek")` (AES-GCM 256, non-extractable) and `auth = HKDF(w, "moose.v1 device-lock auth")` (32 bytes, sent to the home with remote wipe on).
- `share`: 32 random bytes the home keeps; imported as an AES-GCM 256 key.
- The wrap: `inner = AES-GCM(kek, K raw)`; without remote wipe the wrap is `inner`, with it `AES-GCM(share, inner)`. The PIN way's wrap failing to open is the wrong-PIN signal when remote wipe is off.
- The `device` way, for a lock turned off after it was on: a stored non-extractable AES-GCM key is `kek`, and `auth` is 32 random bytes kept beside it, so a copy still needs the home's share, which a removal deletes.

### Stored data (device)

In the `moose` database's `kv` store:

| key | before any lock (today) | once a lock was first turned on |
|---|---|---|
| `key` | the non-extractable storage key | deleted once re-keying ends |
| `account`, `signing-in`, `desk` (the last place) | sealed under `key` | deleted once re-keying ends |
| `lock` | absent | `{v: 1, generation, ways, idle, server?, stale?, rekeying?}`, in the clear |
| `account@2`, `signing-in@2`, `desk@2` | absent | sealed under `K` |
| `drafts`, then `drafts@2` | what is written and not sent, messages on their way and those that failed to send included, with what sends their files again once those are uploaded (ids, keys and names, never what is in them), and the identity that wrote it, sealed under `key` | sealed again under `K`, and the old one deleted, as the account is |
| `lock-auths@2` | absent | each way's `auth` with that way's salt (a proof is used only for the way whose salt it carries), and the last failure count seen, sealed under `K` |
| `recovery-copy` | the copy of an unsaved recovery key, sealed under a key made of the device's own (below) | the same |
| `threadsLooked`, `wentBack` | whether replies of deleted threads were looked for (true or false); after a repair in the desktop app, when its copy was made and whether the person read of it. In the clear: neither says anything of an account or a message | the same |

- `ways`: a list of one or two of `{kind: "pin", salt, m, t, p, digits, wrap}` (`digits` true for a PIN, so the screen shows a number pad), `{kind: "passkey", credentialId, salt, wrap}`; or the single `{kind: "device", key, auth, wrap}`.
- `server` (remote wipe on): `{id}` where `id` is 16 random bytes naming the share at the home, the site the app runs on (each way's `auth` is sent to open it). Each PIN or passkey way then also carries `shared`, the IV its wrap was sealed under the share with.
- `stale`: ids of shares the home may still hold that this device no longer uses.
- A change with remote wipe on stores the new share first (`PUT` with `keep` naming the current one, so the home holds both), then writes the lock naming it, adding the current id to `stale` in the same transaction. Each id in `stale` is deleted at the home (`DELETE`) after the change and at every opening until the home answers 204, then dropped. A crash before the lock is written leaves the device on the current lock, its share kept; the new row is deleted by the device's next `PUT`. A crash after leaves the device on the new lock, with the old id in `stale` (R5).
- `generation`: 16 random bytes, new each time `K` changes (only at the first lock); `rekeying`: the old storage key while re-keying is under way.
- `idle`: minutes, or null for "when the app closes".
- `recovery-copy`: `{iv, sealed}`, AES-256-GCM under HKDF-SHA-256 of the account's `deviceSeed` with the label `moose.v1 recovery-copy`, so what opens it is in `account` and lies behind the lock with it: a locked device's files give nothing of it, not even to someone who knows the account's password, and a remote wipe closes it. It isn't sealed under `K`, as a lock set by a release that doesn't know the record would lose it. Within: the recovery key's public half, and the key itself sealed under a random key that OPAQUE's export key or the passkey's output unwraps; and which of the account's sign-ins that is (the SHA-256 of `wrap/password`, or the passkey's item). On a device without a lock, someone with its files has this one left to guess the password for, each guess with an answer of the home, which limits those by network. The home itself, with those files, needs no answer and can guess without limit, as it can for the vault it keeps. A release from before it leaves it alone; after a sign-out there it stays, sealed for good, until someone signs in there with a release that knows it.
- `drafts`: one record, changed at most about once a second while something is written, and at once when it is emptied. As a message is sent, arrives or fails, it changes in the same write as `account`, or before it: whenever the app ends, the words are in it. It is the one record tabs change together (read, changed and written under the Web Lock `moose-drafts`), where each tab writes its own `account` over the others'; so a message on its way is in both, with the tab that sends it. That tab holds the lock `moose-tab-{id}`: once nobody does, the message wasn't sent. A release from before it (0.6.0) leaves it alone: after a first lock set there it no longer opens, and after a sign-out there it stays, sealed, until a release that knows it starts.
- The history database's `meta` store keeps the same `generation`.
- `stayed`: a number, unsealed; absent, or 0, where nobody ever took a sign-out back. What is noted of this account's leaving lies outside the database (the browser's caches, `localStorage`, and in an app a file beside the databases), each note with the account's marks, a number above that of any before, and whether its home was still being asked or it was decided. A note counts only for the account it names and only above `stayed`, so a refused sign-out is over once this is written, wherever its note still lies. Before a home is asked for a sign-out it may refuse, the number there is written once more: where the full disk refuses that, the sign-out isn't noted until the home agrees, and one cut short meanwhile leaves the account here. Limit: where the disk fills in the moments while the home is asked, takes neither this nor the removal of the notes once the home refused, and the app is ended before either works, the next start takes it for one cut short and deletes what is here.

Re-keying, at the first lock only (the old key is non-extractable and can't be wrapped):
1. Make `K` and the wrap; with remote wipe on, store the share at the home (`PUT`) and seal the wrap again under it.
2. In one transaction: write `lock` with `rekeying` holding the old key and a new `generation`. Then write the history database's `generation`. From here every read tries `K`, then the old key.
3. Seal `account`, `signing-in`, `desk` and `drafts` again under `K` as `account@2`, `signing-in@2`, `desk@2`, `drafts@2`.
4. Seal every kept message again, 500 at a time: a batch is read, opened with the old key (rows that open under `K` are already done), sealed under `K`, and put back in a transaction that writes only rows still holding what was read.
5. Delete `key`, `account`, `signing-in`, `desk`, `drafts` and `rekeying`.

A start that finds `rekeying` unlocks, writes the history database's `generation` again, and resumes at step 3; every step is safe to repeat. Every write of the account or of messages reads `generation` in its own transaction and aborts when it changed, so a tab opened before the change reloads (R10). A tab of a release from before this change writes `account` under the old key, which the new release ignores and deletes once a lock exists: its unsaved changes since the lock are lost, as after any reload, and the engine catches up from its servers.

### Contracts

**Worker requests** (page to worker; `web/src/protocol.ts`):
- `init` answers `{account: false}`, `{account: true}`, or `{locked: {pin?: {digits}, passkey?: {credentialId, salt}, remote?: home}}`. A device whose lock is `device` without remote wipe opens without asking, as today.
- `unlock {pin} | {prf}` answers `{account: true, wrongTries, totalTries}` (`wrongTries`: those the home counted since this device last opened, and `totalTries`: the home's whole count, both 0 without remote wipe), or fails with code `WRONG` ("That PIN isn't right." and, with remote wipe, "N tries left" once 5 or fewer remain; the wrong try that uses the last one fails with `GONE` instead), `GONE` ("This device's data can't be opened. It was removed from your account, too many wrong PINs were tried, or your server was put back to an older backup."), or `UNREACHABLE` ("Your home server, {home}, can't be reached, and this device needs it to unlock. Try again once you're online.").
- `lockState` answers `{pin: boolean, passkey: {credentialId, salt} | null, remote, remoteOffered, idle}`; `remoteOffered` is false off the home's own site or signed out.
- `lockSet {current: {pin} | {prf} | null, pin: {pin} | "keep" | null, passkey: {credentialId, salt, prf} | "keep" | null, remote}`: `current` is the R6 proof (null only when the lock is off); `"keep"` keeps that way's wrap; both null turns the lock off. Each `lockSet` with remote wipe on stores a new share and id at the home, so wraps a copy holds under the old share no longer open, and the failure count starts again. Fails with `WRONG`, `UNREACHABLE` as above, or `AUTH_MISSING` when a kept way's proof isn't known on this device (a lock set before S4 and never opened with that way since).
- `lockIdle {idle}` changes the idle time alone; it needs no proof, since it only shortens or lengthens when the app locks next.
- `eraseDevice` deletes both databases and answers once done; the page reloads into sign-in.

**Home server** (`crates/server`; JSON, base64url binary fields):
- `PUT /v1/account/device-lock` (signed in) `{id, share, auths: [1 to 3 × 32 bytes], keep?: id}` → 204. Stores a row for the session's device key (the same `id` again is the same row) and, in the same transaction, under a lock on the device's rows, deletes every other row of that device except `keep` (the device's current share, while a change is pending). So a device holds at most two rows, and any orphan goes at the next change. 403 `NOT_PERMITTED` where that would delete a row and the session hasn't shown that it holds the device's key. 400 `NOT_PERMITTED` when the session names no device (sessions made before devices were named; signing in again names one). 400 for fields of the wrong length.
- `DELETE /v1/account/device-lock/{id}` (signed in) → 204, deleting that row if it is the account's; 204 too when there is none, so a repeat is harmless.
- `POST /v1/device-lock/open` (no session) `{id, auth}` → 200 `{share, failures}` when `auth` matches any of the row's; 403 `WRONG {tries_left}` after counting a failure; the 10th failure deletes the row; 404 `NOT_FOUND` when no row has that id. Limited to 60 tries an hour per network and four times that per site (an IPv6 /56), past which 429; the per-row count is what bounds guessing. The row's `auth` is stored as SHA-256 and compared in constant time.
- Rows are deleted by: a removal of the row's device, by name or by a stored identity document that revokes it, from a session that showed the key of a device that may erase it, or its own (the same transaction that ends that device's sessions); one signed out by a later device keeps its row, and unlocks with it as before; a key change, which deletes every row of the account except the asking session's device's, and moves those (its current and any pending) to the new device key (same transaction as the session update); the person's own deletion of their account, which tells every device to delete what it kept. Any other deletion, by the operator or of an account left behind for another home, leaves those devices what they keep, so their rows stay, with `name` null and `device_key` empty: they open as before, and go only after ten wrong proofs. Nothing tells the home when such a device is gone, so they are kept for good, about 200 bytes each.

Repeats: `PUT` of the same body is the same row, with its count at 0; `open` with the right `auth` changes nothing, so the count holds every wrong try since the lock was last set.

### Stored data (server)

`device_locks(id BYTEA PRIMARY KEY, name TEXT NULL REFERENCES home_accounts ON DELETE SET NULL ON UPDATE CASCADE, device_key BYTEA NOT NULL, share BYTEA NOT NULL, auth_hashes BYTEA[] NOT NULL, failures INT NOT NULL DEFAULT 0)`, indexed on `(name, device_key)`. At most two rows per device of an account with remote wipe on, 32 bytes of share each. Only the routes above read or write it. The share alone opens nothing: it needs the device's copy and, for a PIN or passkey, the way's secret.

### Moving home

The lock doesn't move along. The app says so at the end of a move, "This device isn't locked here yet.", and offers to set it again. The app runs on its home's site, and its data belongs to that site's origin, so a device keeps unlocking at the site it was locked on, whose row stays there, also once the account left behind is deleted. A removal or key change made at a new home reaches only shares the new home keeps: such a device's share stays at the old home (a move back after a key change deletes the old account's shares with its sessions). Turning remote wipe off, then on at the new home's site, moves it.

### The system's key store

In the Android app and the desktop app on Linux, Android or the keyring can keep what opens the device, so that a copy of its files alone doesn't open what is stored from then on, though nothing is asked at a start. Bytes the browser deleted, the old key's among them, can stay in its files after the move, over many starts, until the database happens to write that file anew; a copy made before still opens with the old key. The website has no such store; a first lock there leaves the same traces.

The page passes the worker's calls on to the app: `keyStore` names the store and this run of the app, `sealKey` seals 32 bytes, `openKey` opens them again. An answer without them is `none` (this run has no store), `later` (it didn't answer properly this time) or `lost` (it works, and this doesn't open with it). Bytes whose SHA-256 isn't the one the device noted count as lost.

Four more ways wrap `K`, beside those above:

- `system`: under a random secret that the store seals. It opens with nothing asked.
- `system-pin`: under HKDF of the PIN's Argon2id output and that secret, for a PIN of digits: a copy of the files can't be used to guess it.
- `finger`: under HKDF of a random secret that opens only with a finger or face the phone calls strong, in the Android app, beside a PIN or password. The secret is sealed by a key of the Android Keystore that wants the finger for each use and is void once a finger or face is added to the phone, or all are removed; the PIN then opens as before, and the way goes from the lock. It goes too whenever `K` is renewed. With remote wipe on it is one more proof at the home.
- `account`: under a random secret in the account's vault, item `device-key/<32 hex>`, which the account's password opens. The device keeps a copy sealed under `K`, and puts it back where the vault lost it or has an older one.

The sealed secret is in the lock once, as `lock.system = {blob, hash, next?: {blob, run}}`. When the store asks for it to be sealed anew, the new blob waits as `next` and takes the other's place once it opened in another run of the app.

**Never the store alone.** Each such device also has a way that needs no store: `account`, or a password of its own (`pin`, not of digits). A move or a change of the lock that would leave neither is refused. A new keyring or a restored phone thus costs one sign-in, not the messages kept on the device.

**The move takes two runs of the app.** The first makes the secrets, has the store seal its own, puts the account's in the vault, sees each open, and notes them (`lock-try`) with nothing about the device changed. A later run sees both open again, and only then makes a new `K` and seals everything under it, as re-keying does. A store may give back in one run what it never wrote down. `K` itself changes since the old one lay beside the data. It starts only on the home's own site, signed in, with no passkey lock, once the person gave the account's password on this device or asked for it in Settings. A recovery key nobody has saved yet goes along, so the move waits until the device has the copy of it that the password opens (`recovery-copy`): making that copy shows that the password opens what the home keeps. If the store then loses its secret and the password is forgotten too, that key is gone with the device's messages.

**Only with room.** Sealing everything again writes about all of it once more
before the old goes, and a browser whose disk fills up meanwhile can lose its
databases whole. So the move, and a first lock set in the apps, ask the app
for the free space first (`freeSpace`), and change nothing without 1.25 times
what the databases take plus 200 MB. The lock notes what they took then
(`took`), and a start that finds this cut short goes on only with room for
what is left. Without it the device opens all the same: both keys stay, new
messages are sealed under the new one, each kept message opens with the one
that sealed it, and Settings says that this part isn't protected yet and how
much to free. Where the room was seen to be there, no message goes to make
some. The website can't ask: there the oldest tenth goes when the quota is
reached, once for each new key.

**A store that doesn't answer** is waited for with no time limit, as the
system may be asking for a password. The person can open the device another
way meanwhile. Once the store answers, the page starts again and opens with
it, unless the device is open by then.

**After the store lost its secret,** the app says so and the person opens the device another way. The new secret then takes the old one's place in the same run. It doesn't wait for a second one, as the way that just opened the device stays: if the new secret is lost too, the person signs in once more and nothing else is lost.

**Stopping.** "Stop using…" wraps `K` without the store. The choice is noted before the lock changes, so that the app ending in between doesn't have the next start move the key back.

**Where neither the device nor the vault has the `account` way's secret,** the
store proves the device's word for a new one, which takes its place in both.

**The vault's items** are emptied (`{v: 1, gone: true}`), never deleted: one that is missing thus always means that the home left it out, which the unlock screen tells apart from a wrong password. A device empties another's item only once the person removed that device or changed the account's keys. A key change carries items it can't read as they are.

What this doesn't do: malware running as the person can ask the store as the app does, and the home, which holds the vault sealed, can refuse to give it, so that the `account` way waits until it does.

### Dependencies

`POST /v1/device-lock/open` is called once per unlock with remote wipe on, timeout 15 s, no retry (the person retries). While the home is out of reach the device can't open anything; the setting says so. No new libraries.

## Risks and threat model

### Failures without an attacker

| failure | users get | contained by |
|---|---|---|
| page closed or crash while re-keying | next start unlocks and resumes | R5's steps, each safe to repeat |
| browser quota reached while re-keying | on the website the batch is retried after the oldest 10% go, as kept messages already are, once for each new key; in the apps nothing goes; either way the device opens and a later start goes on | `History.write`'s quota rule, `Store.room` |
| the browser closes the storage, or a write keeps failing | it is opened again by the next read or write; where that doesn't help, no server is connected to, what wasn't stored is marked as not sent with its words, and storing is tried again after 1 s and up to every 15 s; re-keying goes on at the next start, and storage the browser deleted isn't made anew | `Connection`, `notStored` |
| another tab of this release open | it reloads to the unlock screen | `generation` check on each write |
| a tab of an older release open | its writes after the lock are ignored | `account@2` key |
| home down, remote wipe on | "can't be reached" and no access, including kept messages | the setting's text; turning it off needs the home once, or erase |
| forgotten PIN, lost passkey, 10 wrong tries since the lock was set, the owner's own typos included | "Forgot your PIN?" erases, once the home is seen to have the account, and signs in again; kept messages and an unsaved recovery key lost | R8's warning |
| session with no device (before S11a) | remote wipe can't be turned on: "Sign in again on this device to use remote wipe." | 400 `NOT_PERMITTED` |

### Threats (STRIDE)

- **Spoofing:** anyone can call `open`; it needs the 16-byte `id` (in the profile only) and the right `auth`. Without the profile nothing is learned.
- **Tampering:** the lock record is in the clear; changing it (another salt, `kind`) only makes unwrapping fail, since `K` is under AES-GCM. Swapping a `device` way into a PIN-locked record needs a wrap under a key the attacker doesn't have.
- **Repudiation:** no new actions to attribute.
- **Information disclosure:** a copied profile with remote wipe off: guessing a PIN offline at the Argon2 cost; a passkey's PRF output can't be guessed. With remote wipe on, guesses go through the home's 10-try count. The home learns `SHA-256(auth)` and can guess a PIN offline against it, but holds no copy of the device's data; the home plus a stolen copy is the same as remote wipe off. The plain `lock` record shows that the browser has a locked Moose account, its home's domain, and the way.
- **Denial of service:** someone with the profile can spend the 10 tries and make the data unopenable on purpose; they could equally delete the profile. `open` is rate-limited per network.
- **Elevation of privilege:** the share grants nothing at the home; the device's session token stays inside the sealed account record.

### Personal data

The home keeps, per device with remote wipe on, a random share, a hash of the unlock proof and a failure count: no personal data beyond the device key it already keeps. Deleted with the device's removal, a key change or the person's deletion of the account; after another deletion of it, kept without the device key or the account's name.

### Delivery risks

The other threads changing `store.ts`, `worker.ts` and `App.tsx` (profiles, metadata privacy) mean rebases; each step re-runs the browser suite after rebasing.

## Test strategy

| risk or target | caught by |
|---|---|
| a lock that leaves a CryptoKey or plain-key data (R1) | browser test reads IndexedDB after locking: no `CryptoKey` value in `kv`, no `key`, `account`, `signing-in` |
| wrong PIN opens, right PIN fails (R2) | browser test: PIN lock, reload, wrong then right PIN, account and a kept message shown |
| re-keying loses data (R5) | browser test: kept messages, lock on, reopen; resuming re-keying shown by a test that stops the page after step 2 through a test-only pause (`VITE_MOOSE_TEST_HOOKS`) |
| stale tab writes (R10) | browser test: two pages, lock on in one, the other reloads to the unlock screen |
| passkey lock (R3) | browser test with the virtual authenticator, which gives PRF output, as the sign-up tests use |
| share released to a removed device, past 10 tries, after a key change (R4) | server integration tests in `crates/server/tests/accounts.rs` |
| remote wipe end to end (R4) | browser test: lock with remote wipe; wrong tries counted at the home, "N tries left" from the 5th, told once at the next unlock; the home's row deleted (as a removal does, which the server tests cover), reload: "can't be opened", then erase |
| changes need the current unlock (R6) | browser test: `lockSet` with a wrong current PIN is refused and the old PIN still unlocks |
| "Forgot your PIN?" erases (R8) | browser test: it erases both databases and lands on sign-in |
| a right unlock doesn't reset the count (R4) | server integration test: 9 wrong, 1 right, 1 wrong → gone |
| the store gives back in one run what it loses by the next | browser test: a store that gives something else in the next run leaves the device as it was |
| the store loses its secret later | browser test: the account's password opens the device, and the next start asks nothing |
| a lost `DELETE` after a change leaves the old share releasable | browser test: turn remote wipe off while the home's `DELETE` fails; the next opening deletes the row |
| a lock change stranded by a crash (R5) | left to review: the lock is written only after the home answers the `PUT`, which keeps the current share |
| idle lock (R7) | browser test with the page clock: idle 5 minutes reloads to the unlock screen; not during a call is a read of one condition, left to review |
| Argon2 cost | a timed run in Chromium, reported under the step |

Left untested: Safari and Firefox PRF; Android's WebView memory for 64 MiB Argon2 (the APK build runs in CI, not on a device).

## Rollout and way back

Each step ships in a release. A device's format changes only when its owner turns a lock on; turning it off leaves the new format with the `device` way. Way back: a release without this code can't open a device that was locked (it reads `key` and `account`, both gone), so rolling back means those devices erase and sign in again. That is the point of no return, per device, at its first lock.

## Steps

S1a. feat(web): lock this device with a PIN or passphrase — delivers R1, R2, R5, R8, R9, R10 — proven by the PIN, re-keying, stale-tab and erase browser tests and a timed Argon2 run — after none — ~700 lines — way back: off by default; a locked device needs a release with this code

S1b. feat(web): change or turn off the lock — delivers R6 — proven by the R6 browser test — after S1a — ~250 lines — way back: revert; locks stay as set — worth shipping alone

S1c. feat(web): lock again after a time without use — delivers R7 — proven by the idle browser test — after S1a — ~120 lines — way back: revert

S2. feat(web): lock this device with a passkey, a PIN beside it optional — delivers R3 — proven by the virtual-authenticator browser test — after S1b — ~200 lines — way back: as S1a

S3. feat(server): keep device lock shares for remote wipe — delivers R4's server half — proven by integration tests — after none — ~350 lines — way back: unused rows; drop the table

S4. feat(web): remote wipe for a locked device — delivers R4 — proven by the remote wipe browser test — after S2, S3 — ~300 lines — way back: turning it off in Settings

## Open questions

None. The owner chose the approach on 2026-12-15 and, the same day, delegated every remaining choice ("Go with your recommendation"); the PIN length, Argon2 cost, 10 tries and the 1-hour idle default are made here.
