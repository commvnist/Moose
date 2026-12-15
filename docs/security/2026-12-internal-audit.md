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
  Android apps; and the dependencies, pipelines, images and the
  repository's history for secrets.
- **Evidence:** each finding was shown by a probe run against real
  servers and PostgreSQL, a test, or a traced read. Each fix below carries
  a regression test that failed on the code before it.

## Findings and what was done

Grades: **Blocking** (a failure users or data can meet now), **Should
fix** (makes failure likelier), **Suggestion**.

### Blocking, all fixed

| Finding | Fix |
| --- | --- |
| No way to verify a contact: the core's safety number had no caller, and the app followed a contact's key change silently, so a home server could swap a user's key unnoticed. | Safety numbers and QR codes, a verified mark kept in the vault, and a notice on key changes that holds sending to a verified contact until read (`fb2d9f9`, `6b3ed05`). |
| Before sign-in, a gateway socket could send a 16 MiB frame, and nothing capped sockets, so one client could make the server buffer gigabytes. | 64 KiB and 10 s until sign-in; caps per network, in all and per identity (`5f0b864`). |
| A Join entry revealed the invite's code, so the hosting server or any log reader could reuse a multi-use invite to add a reader. | New invites carry a key derived from the code, and a Join proves the code by a signature instead; the app names invites to servers by the code's hash (`ce5110c`, `a086516`, `3fa5195`). |
| The engine showed a message in the channel the server said, not the one it was sealed for, and deduplicated by the server's id, so a server could move a message between channels or replay it. | Messages are refused outside their sealed channel and deduplicated by a hash of the signed body (`bf78226`). |
| Copied message ids from another server could exhaust the server's message sequence, stopping every send. | Ids outside the expected range are refused; the sequence moves only within a ceiling (`c6647f6`). |
| A member's home server could make another server delete its replica, or make a reachable hub give up its conversation to any domain, with a self-reported failover. | Failover notices act only after their premises are checked locally (`81dff86`). |
| Four slow requests to the relay endpoint held every place for assembling large commits, before any authentication. | The relaying server is checked before the body is read, relay bodies have their own places and a deadline, and request bodies time out (`1bdf94f`). |
| RUSTSEC-2026-0331: `libcrux-kem` 0.0.9 panics on a short X-Wing public key, which a member's key package could carry (the patched version needs OpenMLS release candidates). | Key packages, welcome trees and trees after commits must hold keys of the ciphersuite's length (`f1f2911`). |

### Should fix: fixed

- Anyone could lock an account's password sign-in by starting sign-ins for its name; now only wrong passwords count, per name and network (`86ccbd2`).
- Link-relay waits were unbounded and polled the database every 250 ms (`771cc28`).
- Any member could drain another device's one-time key packages (`439180c`).
- Inbox limits per IPv6 /64 let one /56 flood an inbox (`069a776`).
- A session of a removed or revoked device could still mint sessions (`7c9cb0d`).
- Sessions had no absolute lifetime; now 90 days (`1b468a5`).
- A conversation copy read up to 100,000 entries before its limit and membership checks (`8bba1a8`).
- A Manage Roles holder could grant itself access to a channel hidden from it (`03337af`).
- One device key could be certified by two identities, stalling groups (`d2ca839`).
- A refused lost-branch entry still changed state (`32cbd73`).
- The engine could panic when a group ended while key-package claims were out (`23b6899`).
- History showed messages from devices their owner had revoked (`0d7b1f8`).
- `p521`/`ecdsa` (RUSTSEC-2026-0662, -0675, under webauthn-rs) updated.
- Releases had no signatures and couldn't be rebuilt to the same bytes: see [releases.md](../releases.md).

### Should fix: still open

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
off. No secrets were found in the repository's history beyond test values.
