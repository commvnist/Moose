---
status: proposed
date: 2026-12-09
decision-makers: Nick (project owner)
---

# Technology stack for ComVOIP

## Context and Problem Statement

ComVOIP is a self-hostable platform for voice calls, video calls and text messaging between user accounts, where calls and messages are end-to-end encrypted: an operator running the server, or anyone who takes it over, cannot read messages or hear and see calls.

The repository is empty, so every layer is open. Several choices here are expensive to reverse once data and clients exist: the end-to-end encryption protocol (every stored message and every client's key material depends on it), the server language (all server code), the media server (the call path and its clients' SDKs), the database (stored data) and the client framework (all client code). This record chooses each layer, names the strongest alternative, and says what decided between them.

Versions and dates below were read on 2026-12-09 from the sources listed under More Information.

## Decision Drivers

Driver 5 comes from the owner's request ("the best, cutting edge, and well supported technologies"); driver 1 from the project goal. Drivers 2, 3, 4 and 6 are proposed readings of "self-hostable", "VOIP" and "secure" and stand until the owner confirms them; driver 4, with the owner's platform priorities (More Information item 5), decides the client framework.

1. **End-to-end encryption that holds against the server**, for 1:1 and group messages and for 1:1 and group calls, with forward secrecy and post-compromise security (a stolen key stops working after the next key update).
2. **Self-hostable by one person**: one host, a domain name, and one command to bring it up; no paid licence, no dependency on a vendor's cloud.
3. **Group calls that scale past a handful of people**, which rules out sending every stream to every peer (full mesh).
4. **Clients on web, Windows, macOS, Linux, iOS and Android** from as few codebases as possible.
5. **Well supported and current**: an open standard where one exists, an active project with releases in the last few months, a permissive or compatible licence, and other production users.
6. **Memory safety and a small attack surface** on the server and in the cryptographic core.

## Considered Options

The decision is a stack, so options are compared per layer. Each layer lists the chosen option first.

| Layer | Chosen | Strongest alternative | Others considered |
|---|---|---|---|
| Whole system | New server and protocol built from the parts below | Build on Matrix (self-hosted homeserver, matrix-rust-sdk, Element Call over LiveKit) | XMPP with OMEMO |
| Message E2EE protocol | MLS (RFC 9420) via OpenMLS | Signal protocol (libsignal) | Matrix Olm/Megolm (vodozemac); mls-rs |
| Call E2EE | Per-sender frame keys from the MLS group (RFC 9605 §5.2), applied with WebRTC encoded transforms through LiveKit's custom key provider | LiveKit's built-in shared room key | Discord DAVE / libdave |
| Media server (SFU) | LiveKit server (self-hosted) | mediasoup | Janus, Jitsi Videobridge, custom Pion SFU, full mesh |
| Server language | Rust (tokio + axum) | Go | TypeScript (Node), Elixir |
| App signaling | WebSocket over TLS carrying Protocol Buffers | WebTransport | gRPC-web, plain HTTP polling |
| Accounts and login | Passkeys (WebAuthn) with OPAQUE password fallback | Argon2id-hashed passwords | External OIDC provider only |
| Database | PostgreSQL 18 via sqlx | SQLite | MongoDB / other NoSQL |
| Attachments | Encrypted blobs on local disk, S3-compatible store as an option | S3-compatible store only | Blobs in PostgreSQL |
| Clients | Flutter for all six platforms, with the Rust core bound through flutter_rust_bridge | TypeScript web app + Electron desktop + React Native mobile | Web app + Tauri desktop; fully native per platform |
| Packaging | OCI images + Docker Compose, with Caddy for automatic TLS | Kubernetes Helm chart first | Nix, bare binaries |

## Decision Outcome

Chosen stack, in order of how expensive each layer is to reverse:

1. **Messaging E2EE: MLS, RFC 9420, using OpenMLS (0.9.2, released 2026-12-08).** Ciphersuite: the hybrid post-quantum `MLS_256_XWING_CHACHA20POLY1305_SHA256_Ed25519` that OpenMLS implements, if the spike below shows it works on every client target, so recorded message and call content cannot be decrypted later by a quantum computer (TLS, OPAQUE and signatures stay classical); otherwise the classical `MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519`. The IETF MLS working group has adopted post-quantum ciphersuites (draft-ietf-mls-pq-ciphersuites) but no code point is final, which is acceptable only because ComVOIP clients talk to ComVOIP clients; a later code-point change means new groups use the final suite. MLS is the IETF standard for group end-to-end encryption, gives forward secrecy and post-compromise security to whole groups at a cost that grows with the logarithm of group size, and has a standard architecture document (RFC 9750). OpenMLS is the Rust implementation that Wire's production client library (core-crypto) builds on. A 1:1 conversation is an MLS group of two, so one protocol covers every conversation. Each device is its own MLS client.
2. **Call E2EE: keys derived from the conversation's MLS group, as RFC 9605 (SFrame) §5.2 describes, with `MLS-Exporter("SFrame 1.0 Base Key", "", AEAD.Nk)` per epoch and a per-sender key from it.** Clients hand those keys to LiveKit's custom key provider, which encrypts each encoded audio and video frame on the sender and decrypts on the receiver, so the media server forwards frames it cannot read. A member joining or leaving moves the group to a new epoch, which changes every key. Discord's DAVE protocol (every Discord voice and video call except stage channels since March 2026) uses the same pattern, MLS for keys and per-frame AEAD for media, at large scale. Browsers support the needed encoded-transform API in Chrome and Edge 141+, Firefox 117+ and Safari 15.4+.
3. **Server: Rust, with tokio (1.54) and axum (0.8.9).** The server stays a delivery service that stores and forwards MLS ciphertext and key packages and never holds plaintext, so it runs no group cryptography. What it shares with the clients' Rust core is narrower: the OPAQUE server side (opaque-ke), parsing MLS message framing to enforce one commit order per conversation and to validate key packages, and the Protocol Buffers message types. Go would also be memory-safe and is simpler to write; Rust wins on that shared code and on the compiler ruling out data races in a highly concurrent fan-out server, and the margin is small enough that the team's language skills could reverse it (see More Information).
4. **Media: LiveKit server (Apache-2.0, 1.13.x, released through Oct 2026), self-hosted next to the app server.** A selective forwarding unit with simulcast, AV1/VP9/VP8 and Opus, an embedded TURN server for clients behind strict firewalls, client SDKs for every target platform including Flutter, and end-to-end encryption of media and data channels with a pluggable key provider. The app server mints short-lived LiveKit access tokens with the `livekit-api` crate; LiveKit never sees an encryption key. A standalone coturn is needed only if the embedded TURN proves insufficient.
5. **Database: PostgreSQL 18 (released 2025-09-25) via sqlx 0.9, with compile-time-checked queries and versioned migrations.** It holds accounts, devices, credentials, key packages, conversation membership and queued ciphertext. LISTEN/NOTIFY carries fan-out between server processes until a single host is outgrown; LiveKit adds Redis only for multi-node media.
6. **Accounts: passkeys (WebAuthn, via webauthn-rs 0.6) as the primary login, with OPAQUE (RFC 9807, July 2025, via opaque-ke 4.0) for users who want a password.** OPAQUE means the server never receives the password, not even at registration, so a compromised server cannot log passwords typed into an installed client; a stolen database still allows an offline guessing attack per user (slowed by key stretching), but no precomputed one. Login identity (account) and encryption identity (per-device MLS credential) are separate; adding a device requires approval from an existing device or a recovery key, never only the server's say-so.
7. **Clients: Flutter (Dart) for iOS, Android, Windows, macOS, Linux and web, using LiveKit's Flutter SDK (`livekit_client` 2.15, 2026-12-04) and binding the shared Rust core (MLS, key storage, protocol) through flutter_rust_bridge 2.13.** One UI codebase for six platforms against two for the strongest alternative (TypeScript web and Electron desktop plus React Native mobile), and native WebRTC (libwebrtc) on desktop and mobile, which a Tauri desktop app lacks on Linux (system webview without WebRTC, unchanged as of the latest report read, April 2025). If the web client matters more than mobile, the alternative wins.
8. **App signaling: a single WebSocket per device over TLS, messages encoded as Protocol Buffers** (also LiveKit's own wire format), plus plain HTTPS for login, uploads and key-package fetches.
9. **Attachments: encrypted on the client with a per-file key that travels inside the MLS message; the server stores opaque blobs on local disk by default, or on any S3-compatible store.**
10. **Packaging: OCI images and one Docker Compose file (app server, PostgreSQL, LiveKit, Caddy for automatic TLS certificates).** A Helm chart can follow once someone needs Kubernetes.
11. **Mobile push: content-free wake-up pushes** through APNs and FCM, and UnifiedPush on Android for operators who want no Google dependency; the push carries no message content or sender.

### Consequences

* Good, because every message and call is encrypted with keys only member devices hold, using IETF standards (RFC 9420, 9605, 9750, 9807) rather than a bespoke protocol.
* Good, because the clients share one Rust core for MLS, OPAQUE and the protocol, and the server reuses its OPAQUE, MLS framing and message-type code, so that code is written and tested once.
* Good, because a self-hoster runs one Compose file on one host; nothing requires a paid licence.
* Bad, because MLS requires the server to deliver handshake messages to a group in one agreed order; the server must enforce that order per conversation, which is more server logic than Signal's pairwise model needs.
* Bad, because LiveKit's own frame format is not the SFrame wire format, so keys follow RFC 9605 but frames do not interoperate with other SFrame clients; that is acceptable since only ComVOIP clients join ComVOIP calls.
* Bad, because Flutter's web build is its weakest target (a canvas-rendered page, larger download, weaker accessibility and text selection than an HTML app); if web becomes the main client, a dedicated web client may be worth its cost later.
* Bad, because end-to-end encryption hides content, not metadata: the server and LiveKit still see which accounts talk to whom, when, and how much. Hiding that (sealed sender, padding) is not part of this stack.
* Bad, because the server distributes device keys, so a malicious server could add its own device to a conversation unless users compare safety numbers or a QR code once per contact; clients must offer that verification and show when a member's devices change.
* Bad, because the web client's code is delivered by the server it is meant to be protected from: a compromised server can send a modified web client that reads passwords and keys, so the end-to-end guarantee holds against the server only for installed desktop and mobile clients; the TypeScript web alternative has the same limit.
* Bad, because LiveKit requires a public UDP port range (50000–60000) and a trusted TLS certificate; self-hosters behind NAT need port forwarding or a small VPS.
* Reversing it: the E2EE protocol is the hardest to change, needing every client updated and every conversation re-established; the server language and client framework mean a rewrite of that tier; LiveKit can be replaced behind the call-key interface, with client SDK changes; PostgreSQL can be replaced only with a data migration.

### Confirmation

A spike before the first feature diff confirms the two least-proven links:

1. A Flutter client on web, Android and Linux joins a LiveKit room and decrypts media using per-sender keys fed from an OpenMLS group through the Flutter SDK's custom key provider, and a member removed from the group cannot decrypt frames sent after the removal.
2. The Rust core (OpenMLS, with the X-Wing ciphersuite) builds for every target, the web one via WebAssembly through flutter_rust_bridge, and two clients on different platforms exchange an MLS-encrypted message through the server.

Later, each feature diff checks MLS behaviour against the IETF MLS interop test vectors.

## Pros and Cons of the Options

### Message E2EE: MLS via OpenMLS (chosen)

* Good, because it is the IETF standard for group E2EE (RFC 9420) with an architecture RFC (9750) and extension work still active in 2026.
* Good, because groups get forward secrecy and post-compromise security, with per-member update costs logarithmic in group size.
* Good, because OpenMLS is MIT-licensed Rust, actively released (0.9.2 on 2026-12-08), and used in production by Wire.
* Neutral, because mls-rs (AWS, Apache-2.0/MIT, 0.58 on 2026-11-18, shipped inside Firefox) is an equally sound implementation; OpenMLS wins on its longer record in a shipping messenger (whether mls-rs offers a post-quantum suite was not checked). Both speak RFC 9420 on the wire, so clients on either can share a group, but each stores group state in its own format; swapping means migrating or re-establishing each device's stored groups.
* Bad, because it needs an ordering delivery service and careful handling of concurrent commits.

### Message E2EE: Signal protocol via libsignal

* Good, because it is the most widely deployed and studied messaging E2EE protocol, including post-quantum key agreement.
* Bad, because libsignal is AGPL-3.0, its README says use outside Signal is unsupported, and its APIs change without notice.
* Bad, because groups use sender keys, which lack post-compromise security for the group, and group membership changes cost a pairwise message per member.

### Message E2EE: Matrix Olm/Megolm via vodozemac

* Good, because vodozemac (0.12, 2026-12-02) is a maintained Rust implementation with years of deployment.
* Bad, because Megolm group sessions lack post-compromise security, and it would make sense mainly as part of adopting Matrix as a whole, which brings federation and a much larger protocol surface than this project needs.

### Call E2EE: MLS-derived per-sender keys through LiveKit's custom key provider (chosen)

* Good, because the server never holds a call key, and membership changes rotate keys through the same MLS group that protects the chat.
* Good, because the derivation is the one RFC 9605 §5.2 standardises, and the same shape runs at Discord's scale (DAVE).
* Bad, because each LiveKit SDK's custom key provider must be driven by our code; LiveKit documents it fully only for JavaScript, so the Flutter path is the spike's first check.

### Call E2EE: LiveKit's built-in shared room key

* Good, because it works out of the box.
* Bad, because the documented flow generates the key on the server and hands it out with access tokens, so the server can decrypt every call; it fails driver 1.

### Call E2EE: Discord DAVE / libdave

* Good, because it is deployed at very large scale and was audited.
* Bad, because it is tied to Discord's voice gateway and uses a custom frame format, and the pages read do not state libdave's licence; following RFC 9605 gets the same key design from an open standard.

### Whole system: build on Matrix

* Good, because a self-hosted homeserver, matrix-rust-sdk and Element Call (MatrixRTC over LiveKit) already deliver accounts, E2EE messaging, E2EE group calls and clients on every platform; far less would be built.
* Bad, because Matrix's shipped encryption is Olm/Megolm, whose group sessions lack post-compromise security; MLS for Matrix is still experimental (arewemlsyet.com, last updated 2025-06-20).
* Bad, because federation, room state resolution and the full client-server API are a much larger protocol and attack surface than a single-server platform needs, and the result would be a Matrix deployment rather than ComVOIP.
* This option is the owner's call: it trades the project's own protocol and design freedom for a large head start.

### Whole system: XMPP with OMEMO

* Mature and federated, but OMEMO is a pairwise Signal-style protocol with the same group limits as Signal's, and it would leave group-call encryption to be designed separately, as here.

### Media server: LiveKit (chosen)

* Good, because it is Apache-2.0, released roughly monthly (1.13.6 through 1.13.10 between Aug and Oct 2026), and has first-party SDKs for every ComVOIP target.
* Good, because E2EE, simulcast, embedded TURN and Prometheus metrics come built in; OpenTalk (since 2025, replacing Janus) and Element Call (MatrixRTC) both build on it.
* Bad, because it is an opinionated platform; deep media customisation is harder than with a library.

### Media server: mediasoup

* Good, because it is an ISC-licensed SFU library with full control over routing.
* Bad, because room management, signaling, scaling and every client SDK are left to the application; that is months of work LiveKit already provides, for no gain on any driver.

### Media server: Janus, Jitsi Videobridge, custom Pion SFU, full mesh

* Janus is GPLv3 C code whose strength (SIP interop) is not a goal here.
* Jitsi Videobridge is monolithic and tied to the Jitsi stack.
* A custom Pion SFU means building what LiveKit (itself built on Pion) already is.
* Full mesh sends every stream to every peer, so upload grows with group size; it fails driver 3 beyond about four people.

### Server language: Rust (chosen)

* Good, because it is memory-safe and its compiler rules out data races, and MLS, LiveKit server SDK, WebAuthn and OPAQUE all have maintained Rust crates.
* Good, because the server shares OPAQUE, MLS framing validation and message types with the clients' Rust core.
* Bad, because it compiles more slowly and is harder to learn and hire for than Go.

### Server language: Go

* Good, because it is memory-safe, simple to write and deploy, and LiveKit and Pion are Go.
* Bad, because there is no Go MLS implementation with the deployment record of OpenMLS or mls-rs, so MLS framing validation and OPAQUE would be a second implementation beside the clients' Rust core.

### Server language: TypeScript (Node) and Elixir

* TypeScript (Node) would share code with a web client, but not with mobile or native clients, and has weaker memory and type guarantees on the server.
* Elixir is strong at fan-out but has no maintained MLS implementation.

### App signaling: WebSocket + Protocol Buffers (chosen) vs WebTransport

* Good, because WebSockets work in every browser and through every proxy, and Protocol Buffers give a versioned, compact schema shared by Rust and Dart.
* WebTransport offers multiplexed streams over QUIC, but support across browsers and reverse proxies is not yet universal; the transport can be swapped behind the same message schema later.

### Accounts: passkeys + OPAQUE (chosen)

* Good, because neither credential is ever revealed to the server, so a server breach yields nothing replayable.
* Good, because both are standards (W3C WebAuthn; RFC 9807) with maintained Rust crates.
* Bad, because OPAQUE needs a client-side implementation on every platform (the Rust core provides it).

### Accounts: Argon2id-hashed passwords

* Good, because it is the simplest well-understood option.
* Bad, because the server sees each password at login, so a compromised server can collect them.

### Accounts: external OIDC provider only

* Good for organisations that already run one; worth adding later as an option.
* Bad as the only way in, because a single self-hoster would have to run a second service (Keycloak or Authentik) just to log in.

### Database: PostgreSQL 18 (chosen) vs SQLite

* PostgreSQL is mature, concurrent, supports LISTEN/NOTIFY for fan-out, and is the default for production Rust services via sqlx.
* SQLite would remove one container, but a single writer limits concurrent message delivery and it does not serve several server processes.
* A document store adds nothing: the data is relational (accounts, devices, memberships), and message payloads are opaque ciphertext.

### Clients: Flutter + Rust core (chosen)

* Good, because one Dart codebase reaches all six platforms, with LiveKit's maintained Flutter SDK (E2EE included) and flutter_webrtc (1.7, 2026-11-27) on native libwebrtc.
* Good, because flutter_rust_bridge binds the shared Rust core on every target, including web via WebAssembly.
* Bad, because Flutter's web output is canvas-based: weaker accessibility and larger downloads than an HTML app.

### Clients: TypeScript web app + Electron desktop + React Native mobile

* Good, because the web client is a normal HTML app, the strongest web result of any option, and Electron bundles Chromium with WebRTC on every desktop including Linux; LiveKit has JavaScript and React Native SDKs.
* Bad, because it is two UI codebases (web/desktop and React Native), each Electron app ships its own copy of Chromium, so installs are far larger than a Flutter or Tauri app, and the Rust core reaches the web and Electron through WebAssembly and React Native through a separate native binding.
* This is the right choice instead of Flutter if the web client matters more than mobile; driver 4 and the owner's platform priorities decide it.

### Clients: TypeScript web app + Tauri desktop

* Good, because the web client would be a normal HTML app and Tauri apps are small.
* Bad, because Tauri uses WebKitGTK on Linux, which ships without WebRTC unless rebuilt with it enabled (Tauri discussion #8426, latest report April 2025), so Linux desktop calls would not work; and mobile would still be another codebase.

### Clients: fully native per platform

* Best platform fit, but five or six codebases for one maintainer; it fails driver 4.

### Packaging: Docker Compose + Caddy (chosen) vs Helm first

* Compose runs on any single host with Docker or Podman, which is where most self-hosters start; Caddy obtains and renews certificates with no setup.
* Helm suits clusters, which most self-hosters do not run; it can be added later from the same images.

## More Information

Assumptions whose failure reopens this record:

1. LiveKit's Flutter SDK lets the application set per-participant keys (custom key provider) on web, Android, iOS and desktop. If not, the call layer must patch the SDK or drop to flutter_webrtc with our own SFU signaling.
2. OpenMLS compiles to WebAssembly and runs acceptably in the Flutter web build through flutter_rust_bridge. If not, the web client needs a different MLS binding (for example mls-rs, or the TypeScript ts-mls). That binding must also implement the ciphersuite chosen in Decision Outcome item 1, or every conversation with a web member falls back to the classical suite.
3. LiveKit stays Apache-2.0 and maintained. If its licence or support changes, mediasoup is the fallback, at the cost of building room management.
4. Post-quantum protection: OpenMLS's X-Wing ciphersuite uses a pre-standard code point (0x004D), and an MLS group keeps its ciphersuite for life. Existing groups therefore depend on OpenMLS keeping that code point after draft-ietf-mls-pq-ciphersuites is final; if it drops it, or the final suite uses a different KEM, a new record decides re-establishing those groups on the final suite.
5. The owner's priorities: which platforms must ship first, the expected largest call, who will run servers, and which languages the developers know. A web-first priority favours the Electron option; developers fluent in Go but not Rust favour Go for the server; a wish to join an existing ecosystem favours building on Matrix.

Sources (read 2026-12-09 unless marked):

* MLS protocol, RFC 9420: https://www.rfc-editor.org/rfc/rfc9420
* MLS architecture, RFC 9750: https://www.rfc-editor.org/rfc/rfc9750
* SFrame, RFC 9605 §5.2 (MLS key management, August 2024): https://www.rfc-editor.org/rfc/rfc9605.html
* OPAQUE, RFC 9807 (July 2025): https://www.rfc-editor.org/info/rfc9807
* OpenMLS: https://crates.io/crates/openmls (0.9.2, 2026-12-08)
* mls-rs: https://github.com/awslabs/mls-rs (0.58.0 on crates.io, 2026-11-18)
* Wire core-crypto builds on OpenMLS: https://wireapp.github.io/core-crypto/CHANGELOG.html
* Discord DAVE protocol: https://daveprotocol.com/ and https://discord.com/blog/every-voice-and-video-call-on-discord-is-now-end-to-end-encrypted (18 May 2026)
* LiveKit releases: https://github.com/livekit/livekit/releases (1.13.10, 14 Oct 2026)
* LiveKit encryption: https://docs.livekit.io/transport/encryption/ and https://docs.livekit.io/transport/encryption/start/
* LiveKit self-hosting (embedded TURN, ports): https://docs.livekit.io/transport/self-hosting/deployment/
* Open-source media server comparison (licences): https://webrtc.ventures/2026/06/open-source-webrtc-media-servers/
* Encoded transform browser support: https://caniuse.com/mdn-api_rtcrtpscripttransform
* Tauri on Linux, WebRTC in WebKitGTK: https://github.com/tauri-apps/tauri/discussions/8426
* libsignal (AGPL-3.0, use outside Signal unsupported): https://github.com/signalapp/libsignal
* OpenTalk on LiveKit (15 April 2025): https://opentalk.eu/en/news/webrtc-upgrade-opentalk-switches-livekit
* OpenMLS X-Wing ciphersuite: https://pereq.eu/blog/pq-openmls/ ; MLS post-quantum ciphersuites draft: https://datatracker.ietf.org/doc/draft-mahy-mls-pq/ (replaced by the working group's draft-ietf-mls-pq-ciphersuites, revision 06 July 2026: https://www.ietf.org/archive/id/draft-ietf-mls-pq-ciphersuites-06.html)
* MLS in Matrix status: https://arewemlsyet.com/
* OPAQUE security considerations (offline attack after compromise, no precomputation): https://www.rfc-editor.org/rfc/rfc9807.html
* PostgreSQL 18 release (2025-09-25): https://www.postgresql.org/docs/release/18/
* Crate and package versions: crates.io (axum 0.8.9, tokio 1.54.1, sqlx 0.9.1, webauthn-rs 0.6.2, opaque-ke 4.0.1, livekit-api 0.12.1, vodozemac 0.12.0, flutter_rust_bridge 2.13.0) and pub.dev (livekit_client 2.15.0, flutter_webrtc 1.7.0, flutter_rust_bridge 2.13.0)
