# Internal security audit, December 2026

An internal review of the whole codebase at commit `20ae179` (v0.2.0 plus
the app refinement pass), done before v0.4.0. It is not an outside audit
or penetration test; one is still owed before a 1.0 release.

## Scope and method

- **Standard:** OWASP ASVS 5.0 at Level 2 (the system holds credentials
  and personal data), plus the threat model in design 0001 ("Risks and
  threat model") and decision records 0001 to 0005. The central promise
  checked: a malicious or compromised server (a home, a community's host
  or a federation peer) can't read messages, add a reader, impersonate a
  user or swap keys unnoticed, and an outsider can't reach other users'
  data or exhaust a server cheaply.
- **Areas:** the core (`crates/core`, `crates/proto`); the server's
  accounts and HTTP surface; its gateway, delivery, communities, inbox
  and calls; its federation (peers, relays, moves, replicas, failover);
  the client engine and its WebAssembly bindings; the web, desktop and
  Android apps; and the dependencies, pipelines and images. The
  repository's history was searched for common secret patterns (private
  key blocks, cloud and GitHub token formats, assigned passwords) with
  `git log -p`, not with a dedicated scanner.
- **Evidence:** each finding was shown by a probe run against real
  servers and PostgreSQL, a test, or a traced read. Each code fix below
  carries a regression test that failed on the code before it; the
  dependency update and release signing are shown by the runs in their
  commits. Every fix was reviewed independently, in rounds, until no
  blocking finding stood.

## Findings and what was done

Grades: **Blocking** (a failure users or data can meet now), **Should
fix** (makes failure likelier), **Suggestion**.

### Blocking, fixed

| Finding | Fix |
| --- | --- |
| No way to verify a contact: the core's safety number had no caller, and the app followed a contact's key change silently, so a home server could swap a user's key unnoticed. | Safety numbers and QR codes, a verified mark kept in the vault, and a notice on key changes that holds sending to a verified contact until read (`fb2d9f9`, `6b3ed05`). |
| Before sign-in, a gateway socket could send a 16 MiB frame, and nothing capped sockets, so one client could make the server buffer gigabytes. | 64 KiB and 10 s until sign-in; at most 16 sockets signing in per network and 512 in all; signed-in sockets at most 64 per network and 128 per site (an IPv4 address or IPv6 /56), 8 and 16 for identities that are members of nothing, and 32 per identity (`5f0b864`, `7225a2d`). A network can still hold about 1 GiB in partial frames, since released apps send commits of up to 15 MiB in one frame; lowering the frame limit waits for apps that send large commits in parts. |
| The engine showed a message in the channel the server said, not the one it was sealed for, and deduplicated by the server's id, so a server could move a message between channels or replay it. | Messages are refused outside their sealed channel and deduplicated by a hash of the signed body (`bf78226`). Deduplication holds for texts the engine opened in its current run (see "still open"). |
| Copied message ids from another server could exhaust the server's message sequence, stopping every send. | Ids outside the expected range are refused; a copy may move the sequence at most 2^32, and never past 2^52 (`c6647f6`, `398ab64`). |
| A member's home server could make another server delete its replica, or make a reachable hub give up its conversation to any domain, with a self-reported failover. | Failover notices act only after their premises are checked locally (`81dff86`). |
| Four slow requests to the relay endpoint held every place for assembling large commits, before any authentication. | Relayed bodies have their own places, at most one per network, and a deadline, and request bodies time out (`1bdf94f`, `e695e19`). The relaying server's signature is still checked only after the body is read (see "still open"). |
| RUSTSEC-2026-0331: `libcrux-kem` 0.0.9 panics on a short X-Wing public key, which a member's key package could carry (the patched version needs OpenMLS release candidates). | Key packages, welcome trees and trees after commits must hold keys of the ciphersuite's length (`f1f2911`). |

### Blocking, staged

| Finding | What ships now |
| --- | --- |
| A Join entry reveals the invite's code, so the hosting server or any log reader can reuse a multi-use invite to add a reader. | Replay and the server now accept invites that carry a key derived from the code (`CreateInvite.code_key`) and Joins that prove the code by a signature instead of revealing it (`ce5110c`, `c6a75ba`). Apps write that form only from a later release, so that apps and servers already released, which can't read it, have updated first (`e594792`). The invite page's preview names an invite by its code's hash (`3fa5195`); registration still takes the code itself, since every log reader holds the hash (`213c923`). |

### Should fix: fixed

- Anyone could lock an account's password sign-in by starting sign-ins for its name. Now only wrong passwords count: 10 a minute per name and site, and 100 an hour per name from anywhere, charged before the check and given back unless it fails (`86ccbd2`, `2ba292d`). Someone making 100 wrong guesses an hour from many sites still holds off password sign-in (not passkeys) while they keep at it.
- Link-relay waits were unbounded and polled the database every 250 ms: now 1 per relay slot, 8 per site, 1,024 per process, woken when a message arrives (`771cc28`, `5801c90`).
- Any member could drain another device's one-time key packages: each claimer gets 4 of a device's packages an hour and everyone together 10, taken before the claim looks (`439180c`, `21b5d69`). Three or more members acting together can still take all 10 an hour; claims are not yet tied to a pending add.
- Inbox limits per IPv6 /64 let one /56 flood an inbox, and one site could fill a recipient's stranger allowance: now counted per /56, with 10 new stranger items an hour per recipient and site (`069a776`, `eb9c582`).
- A session of a removed or revoked device could still mint sessions (`7c9cb0d`).
- Sessions had no absolute lifetime; now 90 days (`1b468a5`).
- A conversation copy read up to 100,000 entries before its limit and membership checks, and up to about 1.6 GB: the copy place is taken first, and a log past 64 MiB is refused while it is read (`8bba1a8`, `6e9c5bf`).
- A refused lost-branch entry still changed state (`32cbd73`).
- The engine could panic when a group ended while key-package claims were out (`23b6899`).
- History showed messages from devices their owner had revoked (`0d7b1f8`).
- `p521`/`ecdsa` (RUSTSEC-2026-0662, -0675, under webauthn-rs) updated.
- Releases had no signatures and couldn't be rebuilt to the same bytes: see [releases.md](../releases.md).

### Should fix: still open

- A Manage Roles holder can grant itself access to a channel hidden from it. The first fix was reverted (`afeb47f`): it refused logs already stored, which stops a server from starting, and the app's own "make private" by moderators. Staged fix: judge only the bits an overwrite changes, for entries after a cut-off.
- One device key can be listed by two identities, which can stall a group. The first fix was reverted (`e5bd601`): it refused stored logs and let a member block another's Join or device revocation by listing their device first. Staged fix: the device countersigns its certificate, judged for entries after a cut-off.
- A relayed request's peer signature is checked only after its body is read, so a client may name any server that has a card and hold one large-body place per network for up to the body's time limit. Staged fix: the relaying home signs the body's SHA-256 in a header the hub checks before reading the body.
- Relay streams are capped only per relaying domain, which the sender names itself; copies replace their groups and segments wholesale from what the hub lists.
- Message deduplication holds within one run of the engine: after a reload, a server can resend an old text under a new id. History accepts any device of a member who left or changed keys.
- The check on a tree carried inside a welcome has no test of its own (the key-package, commit-tree and separate welcome-tree checks do).
- Clients don't yet show when a contact's devices change (ADR 0001). QR scanning works only where the browser offers BarcodeDetector; elsewhere people compare the numbers.
- Control messages (keyring requests and answers) need only reader status, so a timed-out member can still store ciphertext in a channel.
- Commit leases can be held by two devices of one member taking turns; server-wide reply places can be held by a few members; no storage quota per community.
- The server can roll back vault items (their version isn't bound in the encryption).
- No sign-out that removes the current device; users can't list or end other sessions; sign-in events aren't logged.
- Keys on desktop and Android are not in the OS keystore (another branch is adding this).
- Android release builds are debuggable and debug-signed; desktop installers are unsigned.
- Server text is shown as the app's own words in some errors.
- Header read timeouts rely on the reverse proxy (Caddy).
- Build-time `tar` advisories (GHSA, `tar` <= 8.0.1) under the desktop's electron-builder and Android's Capacitor CLI: no fix within their version ranges; they only unpack the tools' own packages.
- Other dependency advisories, judged not reachable: `libcrux-hmac-drbg` 0.0.1 (no output length that is a multiple of 65,536 is asked for), `crypto-bigint` 0.5.5 (pulled in by `opaque-ke`'s generic curve code; the ristretto255 suite doesn't use it), `libcrux-kem` 0.0.9's RUSTSEC-2026-0330 (a short encapsulation seed; seeds come from the device's own random generator), `curve25519-dalek` 4.1.3 (only its AVX-512 backend, which stable builds don't use), `libsqlite3-sys` (in the lock file only; never built).
- GitHub Actions don't run (billing), so no tests, scans or provenance run on pushes.

### Checked and sound

Signatures (`verify_strict`, one context string per purpose), nonces and
HKDF labels; size limits before protobuf decoding; MLS membership checks;
per-frame membership checks on the gateway; SQL binding everywhere; the
LiveKit webhook's HMAC and body hash; outbound HTTP to other servers
(HTTPS only, no redirects, public addresses checked at connect time); peer
signatures binding both domains, method, path, body and time; no HTML
sinks in the web app; Electron with context isolation, the sandbox and no
Node in pages; Android WebView with file access, cleartext and backups
off. The history search found only test values (a test LiveKit secret,
the installer's checks of generated ones).
