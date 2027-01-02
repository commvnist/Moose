---
status: accepted
date: 2026-12-09
decision-makers: Nick (project owner)
---

# Technology stack for Moose

**Since 2027-01-01** one server process serves a server, and Valkey is gone:
the server keeps in memory what it kept there, but for what each account
sent, which is in the database (record 0006). LiveKit runs alone. What this
record says of Valkey, of several processes (choice 8) and of LiveKit's
multi-node mode is how it was decided then.

> **Passkeys removed since 0.19.0.** Passkeys were an added way to sign in on the website only, which each app had to be helped around, and they are gone. An account signs in with its name, password (OPAQUE) and account code, or with the recovery key. What follows on passkeys is how it was.

## Context and Problem Statement

Moose is a self-hostable platform for voice calls, video calls and text messaging between user accounts, where calls and messages are end-to-end encrypted: an operator running the server, or anyone who takes it over, cannot read messages or hear and see calls.

The repository is empty, so every layer is open. Several choices are expensive to reverse once data and clients exist: the end-to-end encryption protocol (every stored message and every device's key material depends on it), the server language (all server code), the media server (the call path and its client SDKs), the database (stored data) and the client stack (all client code). This record chooses each layer, names the strongest alternative, and says what decided between them.

The owner has set four constraints (2026-12-09):

* Platforms, in order: web app, then desktop app, then Android app. The owner named no iOS app; this record treats iOS as out of scope (see More Information).
* Moose builds its own server and protocol rather than building on an existing ecosystem such as Matrix.
* The server is written in Rust.
* Scale: "Say 20, but build it for performance and scalability", read here as calls of about 20 people that must scale beyond that by adding nodes.
* Reuse: "Lets reuse what we can, but only if its well supported and won't affect our security"; applied here to keep LiveKit for the call media path.

Versions and dates below were read on 2026-12-09 from the sources under More Information.

## Decision Drivers

Drivers 1, 3, 4, 5 and 7 come from the owner's request and answers; drivers 2 and 6 are proposed readings of "self-hostable" and "secure" and stand until the owner confirms them.

1. **End-to-end encryption that holds against the server**, for 1:1 and group messages and for 1:1 and group calls, with forward secrecy and post-compromise security (a stolen key stops working after the next key update).
2. **Self-hostable by one person**: one host, a domain name and one command to bring it up; no paid licence and no vendor cloud.
3. **Group calls of about 20 people, scaling out beyond that** by adding nodes rather than rewriting.
4. **Clients for web first, then desktop (Windows, macOS, Linux), then Android**, from as few codebases as possible.
5. **Best, cutting edge and well supported**: an open standard where one exists, an active project with releases in the last few months, a compatible licence, and other production users.
6. **Memory safety and a small attack surface** on the server and in the cryptographic core.
7. **Own server and protocol, server in Rust** (owner's decision).

## Considered Options

The decision is a stack, so options are compared per layer; the chosen option comes first.

| Layer | Chosen | Strongest alternative | Others considered |
|---|---|---|---|
| Whole system | New server and protocol built from the parts below (owner's decision) | Build on Matrix | XMPP with OMEMO |
| Message E2EE protocol | MLS (RFC 9420) via OpenMLS | Signal protocol (libsignal) | Matrix Olm/Megolm (vodozemac); mls-rs |
| Call E2EE | Per-sender frame keys from the MLS group (RFC 9605 §5.2), applied with WebRTC encoded transforms through LiveKit's custom key provider | LiveKit's built-in shared room key | Discord DAVE / libdave |
| Media server (SFU) | LiveKit server, self-hosted | mediasoup driven from the Rust server (own call protocol) | Custom Rust SFU on str0m, Janus, Jitsi Videobridge, custom Pion SFU, full mesh |
| Server language | Rust (tokio + axum) (owner's decision) | Go | TypeScript (Node), Elixir |
| App signaling | WebSocket over TLS carrying Protocol Buffers | WebTransport | gRPC-web, HTTP polling |
| Fan-out between server nodes | Valkey pub/sub (shared with LiveKit) | NATS | PostgreSQL LISTEN/NOTIFY |
| Accounts and login | OPAQUE passwords on every client, passkeys as an added option where they work | Passkeys as the primary login | Argon2id-hashed passwords; external OIDC provider only |
| Database | PostgreSQL 18 via sqlx | SQLite | Document stores |
| Attachments | Encrypted blobs on local disk, S3-compatible store as an option | S3-compatible store only | Blobs in PostgreSQL |
| Client UI | One TypeScript + React web app | Svelte or Solid web app | Flutter |
| Desktop shell | Electron wrapping the web app | Tauri | Native per OS |
| Android shell | Capacitor wrapping the web app, plus a small Kotlin plugin for calls and push | React Native | Tauri 2 (Android); native Kotlin; Flutter |
| Client crypto core | Rust core (OpenMLS, OPAQUE client, protocol) compiled to WebAssembly | ts-mls (TypeScript MLS) | Native bindings per platform |
| Packaging | OCI images + Docker Compose, Caddy for automatic TLS | Kubernetes Helm chart first | Nix, bare binaries |

## Decision Outcome

Chosen stack, in order of how expensive each layer is to reverse:

1. **Messaging E2EE: MLS, RFC 9420, using OpenMLS (0.9.2, released 2026-12-08).** MLS is the IETF standard for group end-to-end encryption; it gives forward secrecy and post-compromise security to whole groups at a per-member cost that grows with the logarithm of group size, and has a standard architecture (RFC 9750). OpenMLS is the Rust implementation Wire's production client library (core-crypto) builds on. A 1:1 conversation is an MLS group of two, so one protocol covers every conversation; each device is its own MLS client. Ciphersuite: the hybrid post-quantum `MLS_256_XWING_CHACHA20POLY1305_SHA256_Ed25519` that OpenMLS implements, if the spike below shows it works in the WebAssembly build, so recorded message and call content cannot be decrypted later by a quantum computer (TLS, OPAQUE and signatures stay classical); otherwise the classical `MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519`. The IETF MLS working group's post-quantum ciphersuites draft (draft-ietf-mls-pq-ciphersuites) has no final code points yet, which is acceptable only because Moose clients talk to Moose clients.
2. **Call E2EE: each device makes its own frame key and gives it to each other device in the call by HPKE (RFC 9180, the suite of the MLS groups), as design 0014 describes.** Clients hand those keys to LiveKit's custom key provider, which encrypts each encoded audio and video frame on the sender and decrypts on the receiver, so the media server forwards frames it cannot read. Until 0.17 the keys came from an MLS group of the call, as RFC 9605 (SFrame) §5.2 describes; there one member's changed app could take the sound from everybody. Discord's DAVE protocol (every Discord voice and video call except stage channels since March 2026) uses such a group at large scale. Since 0.14 the voice is also sent evenly (`web/src/callSound.ts`): a constant Opus bitrate with nothing left out in silence, no loudness beside it, each packet padded to one size before it is encrypted, and silence sent in place of the microphone while a push-to-talk key isn't held. At lower rates Opus codes speech in a way that the first byte of a packet, which LiveKit leaves readable, tells from silence. So every packet is *sealed*: it goes whole behind two bytes that never change, the first of which is the only one left readable. "Less data" sends 24 kbps, a packet each 40 ms. Since 0.16 a clock of its own also lets the packets go, at either bitrate, at most 20 ms after they come: an encoder takes a little longer over some sounds than over others, and at 96 kbps this showed in when they left (mean difference 0.08 ms; a test that knew when there was sound found it in 19 of 30 one-minute calls). Measured on the wire before the media server, in Chromium and Firefox on one computer, from the first packet on, with four computer voices, quiet speech, music and noise, lost packets and changes of the setting: at "Less data" the first byte, size, count, marker bit, sequence and timestamps are the same in sound and silence, at about 19 MB an hour for each person heard instead of 60. In Chromium, that test finds the moments of sound in 2 of 30 calls at "Less data" and 3 of 30 at "Standard" with the clock, and in 2 of 30 tests on silence (chance alone: 1 or 2). Not measured: people's own voices, Safari, phones, a real network. So neither the media server nor the network sees who speaks when; they still see who is in a call, who is muted, and the size of its pictures. The encoded-transform API this needs is in Chrome and Edge 141+, Firefox 117+, Safari 15.4+, Chrome for Android, and Electron (Chromium).
3. **Client: one TypeScript web app (React 19, Vite 8, LiveKit's `livekit-client` 2.26 and `@livekit/components-react`), shipped three ways in the owner's order: as a website, as an Electron (45) desktop app for Windows, macOS and Linux, and as a Capacitor (9) Android app.** The same UI, call code and encryption code run on every target, so the web app the owner wants first is the whole client and each later platform is a shell around it. LiveKit's custom key provider is documented for its JavaScript SDK, which is the one every target uses. Electron bundles Chromium, so WebRTC and encoded transforms work identically on every desktop, Linux included. The Android shell adds one small Kotlin plugin for what a web view cannot do: a foreground service that keeps a call alive with the screen off, Android's incoming-call notification, and push.
4. **Client crypto core: one Rust crate (OpenMLS, the OPAQUE client from opaque-ke, message types) compiled to WebAssembly with wasm-bindgen, running in a Web Worker on every client.** OpenMLS has a `js` feature for this and builds `wasm32-unknown-unknown` in its CI, though it does not test it there; the spike confirms it. Keys at rest are wrapped with a non-extractable WebCrypto key in IndexedDB on the web, with Electron's `safeStorage` on desktop, and with the Android Keystore through the Kotlin plugin.
5. **Server: Rust, with tokio (1.54) and axum (0.8.9)** (owner's decision). The server is a delivery service: it stores and forwards MLS ciphertext and key packages and never holds plaintext. It shares with the client core the OPAQUE server side, the parsing of MLS message framing (to enforce one commit order per conversation and to validate key packages) and the Protocol Buffers message types. Each server process is stateless apart from its open WebSockets, so more processes can run behind the proxy. The per-conversation commit order is decided in PostgreSQL (a commit is accepted only if the conversation's stored epoch still matches), so any process can accept a commit.
6. **Media: LiveKit server (Apache-2.0, 1.13.x, released through Oct 2026), self-hosted.** A selective forwarding unit with simulcast and dynacast (each receiver gets only the layers it shows), AV1/VP9/VP8 and Opus, an embedded TURN server for clients behind strict firewalls, and end-to-end encryption of media and data with a pluggable key provider. A 20-person call fits on one node; more rooms or larger calls are spread across nodes that coordinate through Redis-protocol storage (Valkey). The app server mints short-lived LiveKit access tokens with the `livekit-api` crate; LiveKit never sees an encryption key. Calls use LiveKit's own signaling protocol and client SDK; Moose's own protocol covers accounts, messaging and call keys. The owner confirmed this split (2026-12-09): reuse well-supported components where they do not weaken security, which LiveKit meets because it never holds a call key.
7. **Database: PostgreSQL 18 (released 2025-09-25) via sqlx 0.9, with compile-time-checked queries and versioned migrations.** It holds accounts, devices, credentials, key packages, conversation membership and queued ciphertext. Read replicas and partitioning of the message queue by conversation are the scaling path when one primary is outgrown.
8. **Fan-out: Valkey (9.x, BSD-licensed, a Linux Foundation project) pub/sub carries messages and presence between app-server processes,** the same Valkey that LiveKit uses for multi-node. One extra container serves both, instead of a separate message broker.
9. **Accounts: OPAQUE passwords (RFC 9807, July 2025, via opaque-ke 4.0) as the login on every client, with passkeys (WebAuthn, via webauthn-rs 0.6) as an added option where they work.** A passkey is bound to the domain of the page that creates it, and the Electron and Android apps load their code from their package rather than from the self-hoster's domain, so passkeys work on the website but in the apps only through extra steps that the spike checks (on Android, the system Credential Manager plus a Digital Asset Links file each server publishes). OPAQUE runs in the shared Rust core, so it works identically everywhere. OPAQUE means the server never receives the password, not even at registration, so a compromised server cannot log passwords typed into an installed client; a stolen database still allows an offline guessing attack per user (slowed by key stretching), but no precomputed one. Login identity (account) and encryption identity (per-device MLS credential) are separate; adding a device requires approval from an existing device or a recovery key, never only the server's say-so.
10. **App signaling: one WebSocket per device over TLS, messages encoded as Protocol Buffers** (also LiveKit's own wire format), plus plain HTTPS for login, uploads and key-package fetches.
11. **Attachments: encrypted on the client with a per-file key that travels inside the MLS message;** the server stores opaque blobs on local disk by default, or on any S3-compatible store.
12. **Packaging: OCI images and one Docker Compose file (app server, PostgreSQL, Valkey, LiveKit, Caddy for automatic TLS certificates).** A Helm chart can follow from the same images once someone needs Kubernetes.
13. **Android push: content-free wake-up pushes through FCM, with UnifiedPush as an option** for operators who want no Google dependency; a push carries no message content or sender.

### Performance targets

Confirmed by the owner (2026-12-09); each is measured by a load test before the feature ships.

* A 20-person video call (720p simulcast, every camera on) runs on one LiveKit node of 4 vCPUs with no participant's outbound packet loss above 2%.
* A text message reaches every online member's device within 300 ms at the 95th percentile, measured on one host, with 1,000 connected devices.
* Adding a second app-server process and a second LiveKit node needs only configuration, no code change.

### Consequences

* Good, because every message and call is encrypted with keys only member devices hold, using IETF standards (RFC 9420, 9605, 9750, 9807) rather than a bespoke protocol.
* Good, because one TypeScript app and one Rust crypto core serve all three platforms, and the web app the owner wants first is already the whole client.
* Good, because the server reuses the core's OPAQUE, MLS framing and message-type code, so that code is written and tested once.
* Good, because a self-hoster runs one Compose file on one host; nothing requires a paid licence.
* Bad, because MLS needs the server to deliver handshake messages to a group in one agreed order, which is more server logic than Signal's pairwise model needs.
* Bad, because LiveKit's frame format is not the SFrame wire format, so keys follow RFC 9605 but frames do not interoperate with other SFrame clients; acceptable since only Moose clients join Moose calls.
* Bad, because end-to-end encryption hides content, not metadata: the server and LiveKit still see which accounts talk to whom, when, and how much.
* Bad, because the server distributes device keys, so a malicious server could add its own device to a conversation unless users compare safety numbers or a QR code once per contact; clients must offer that verification and show when a member's devices change.
* Bad, because the website's code is delivered by the server it is meant to be protected from: a compromised server can send a modified web client that reads passwords and keys. The end-to-end guarantee holds against the server only for the Electron and Android apps, which ship their code in a signed package rather than loading it from the server; they must never load app code remotely.
* Bad, because an Electron app ships its own copy of Chromium, so the desktop download is far larger than a native or Tauri app, and Chromium security updates must be shipped promptly.
* Bad, because a Capacitor app's call reliability with the screen off depends on the Kotlin plugin; that is the riskiest part of the Android client.
* Bad, because LiveKit needs TCP port 7881 and UDP port 7882 open to the internet, and a trusted TLS certificate; self-hosters behind NAT need port forwarding or a small VPS.
* Reversing it: the E2EE protocol is the hardest to change, needing every client updated and every conversation re-established; the server language means a server rewrite; the Electron and Capacitor shells can each be replaced without touching the web app; LiveKit can be replaced behind the call-key interface with client changes; PostgreSQL only with a data migration.

### Confirmation

A spike before the first feature diff confirms the least-proven links:

1. The Rust core (OpenMLS with the X-Wing ciphersuite) builds to WebAssembly and two browser clients exchange an MLS-encrypted message through the server.
2. Browser clients join a LiveKit room and decrypt media with per-sender keys fed from that MLS group through `livekit-client`'s custom key provider, and a member removed from the group cannot decrypt frames sent after the removal.
3. The same app in Electron on Linux and in Capacitor on Android joins the call; on Android, the call keeps its audio for five minutes with the screen off.
4. A passkey registered on the website for a self-hosted domain signs in from the packaged Electron app (Linux, Windows, macOS) and from the Android app through the Credential Manager, with the Digital Asset Links file served by Caddy. If not, passkeys stay a website-only option.
5. Two LiveKit nodes run in multi-node mode against Valkey 9, and a participant whose connection lands on the second node joins, publishes to and receives from a room hosted on the first.

Later, each feature diff checks MLS behaviour against the IETF MLS interop test vectors, and the performance targets get load tests.

## Pros and Cons of the Options

### Whole system: own server and protocol (chosen) vs build on Matrix

* The owner chose to build Moose's own server and protocol.
* Matrix (self-hosted homeserver, matrix-rust-sdk, Element Call over LiveKit) would have delivered accounts, messaging and calls on every platform with far less to build, but its shipped encryption is Olm/Megolm, whose group sessions lack post-compromise security; MLS for Matrix is still experimental (arewemlsyet.com, updated 2025-06-20); and federation is a much larger protocol and attack surface than a single-server platform needs.
* XMPP with OMEMO is mature and federated, but OMEMO is a pairwise Signal-style protocol with the same group limits as Signal's, and call encryption would still be designed separately, as here.

### Message E2EE: MLS via OpenMLS (chosen)

* Good, because it is the IETF standard for group E2EE (RFC 9420), with an architecture RFC (9750) and extension work still active in 2026.
* Good, because groups get forward secrecy and post-compromise security, with per-member update costs logarithmic in group size.
* Good, because OpenMLS is MIT-licensed Rust, actively released (0.9.2 on 2026-12-08), used in production by Wire, and offers a hybrid post-quantum ciphersuite.
* Neutral, because mls-rs (AWS, Apache-2.0/MIT, 0.58 on 2026-11-18, shipped inside Firefox) is an equally sound implementation; OpenMLS wins on its longer record in a shipping messenger (whether mls-rs offers a post-quantum suite was not checked). Both speak RFC 9420 on the wire, but each stores group state in its own format, so swapping means migrating or re-establishing each device's stored groups.
* Bad, because it needs an ordering delivery service and careful handling of concurrent commits.

### Message E2EE: Signal protocol via libsignal

* Good, because it is the most widely deployed and studied messaging E2EE protocol, including post-quantum key agreement.
* Bad, because libsignal is AGPL-3.0, its README says use outside Signal is unsupported, and its APIs change without notice.
* Bad, because groups use sender keys, which lack post-compromise security for the group, and membership changes cost a pairwise message per member.

### Message E2EE: Matrix Olm/Megolm via vodozemac

* Good, because vodozemac (0.12, 2026-12-02) is a maintained Rust implementation with years of deployment.
* Bad, because Megolm group sessions lack post-compromise security, and the protocol makes most sense as part of Matrix, which the owner ruled out.

### Call E2EE: MLS-derived per-sender keys through LiveKit's custom key provider (chosen)

* Good, because the server never holds a call key, and membership changes rotate keys through the same MLS group that protects the chat.
* Good, because the derivation is the one RFC 9605 §5.2 standardises, and the same shape runs at Discord's scale (DAVE).
* Good, because the JavaScript SDK, the one every Moose client uses, is the one whose custom key provider LiveKit documents.

### Call E2EE: LiveKit's built-in shared room key

* Good, because it works out of the box.
* Bad, because the documented flow generates the key on the server and hands it out with access tokens, so the server can decrypt every call; it fails driver 1.

### Call E2EE: Discord DAVE / libdave

* Good, because it is deployed at very large scale and was audited.
* Bad, because it is tied to Discord's voice gateway and uses a custom frame format, and the pages read do not state libdave's licence; RFC 9605 gives the same key design as an open standard.

### Media server: LiveKit (chosen)

* Good, because it is Apache-2.0, released roughly monthly (1.13.6 through 1.13.10 between Aug and Oct 2026), and its JavaScript SDK (`livekit-client` 2.26, 2026-12-08) serves every Moose client.
* Good, because E2EE, simulcast, dynacast, embedded TURN, multi-node scaling and Prometheus metrics come built in; OpenTalk (since 2025, replacing Janus) and Element Call both build on it.
* Bad, because it is an opinionated platform; deep media customisation is harder than with a library.

### Media server: mediasoup driven from the Rust server

* Good, because mediasoup publishes a Rust crate (0.36, 2026-12-07, "Cutting Edge WebRTC Video Conferencing in Rust") that the app server can drive directly, so calls would run over Moose's own signaling protocol from its own Rust server, while mediasoup's C++ media workers do the SFU routing, simulcast layer selection and congestion feedback. It is ISC-licensed.
* Good, because it is the cheapest way to make the call path Moose's own protocol, if the owner wants that (driver 7).
* Bad, because room management, multi-node routing between servers, TURN, reconnection, and the client side (mediasoup-client plus encoded-transform E2EE wiring) are left to this project; LiveKit provides all of them, along with the client SDK every Moose target uses, and driver 3 depends on the multi-node part.
* It becomes the right choice if the owner wants the call protocol to be Moose's own; the call-key interface keeps that swap open later.

### Media server: custom Rust SFU on str0m

* str0m (0.26, 2026-11-22) is a maintained, sans-I/O Rust WebRTC library with bandwidth estimation and simulcast, and its examples include a small SFU.
* It would be pure Rust end to end, but SFU forwarding policy, room management, multi-node routing, TURN and the client side would all be built here, more than with mediasoup.

### Media server: Janus, Jitsi Videobridge, custom Pion SFU, full mesh

* Janus is GPLv3 C code whose strength (SIP interop) is not a goal here.
* Jitsi Videobridge is monolithic and tied to the Jitsi stack.
* A custom Pion SFU means building what LiveKit (itself built on Pion) already is.
* Full mesh sends every stream to every peer, so each participant's upload grows with the call; it cannot reach 20 people (driver 3).

### Server language: Rust (chosen) vs Go

* The owner chose Rust. It is memory-safe, its compiler rules out data races in a highly concurrent fan-out server, and the server reuses the client core's OPAQUE, MLS framing and message-type code.
* Go would have been the strongest alternative: memory-safe, simple, and the language of LiveKit and Pion, but with no MLS implementation of OpenMLS's or mls-rs's record, so that code would exist twice.
* TypeScript (Node) and Elixir have weaker type guarantees on the server or no maintained MLS implementation.

### App signaling: WebSocket + Protocol Buffers (chosen) vs WebTransport

* WebSockets work in every browser and through every proxy, and Protocol Buffers give a versioned, compact schema shared by Rust and TypeScript.
* WebTransport offers multiplexed streams over QUIC, but support across browsers and reverse proxies is not yet universal; the transport can be swapped behind the same message schema later.

### Fan-out: Valkey (chosen) vs NATS vs PostgreSQL LISTEN/NOTIFY

* Valkey is already in the deployment for LiveKit's multi-node mode, so it adds no service.
* NATS is a stronger message broker (persistence, subject wildcards) but is a second service to run for no present need.
* PostgreSQL LISTEN/NOTIFY needs nothing extra but puts every delivery through the database's single notification queue, the first thing to saturate as connections grow.

### Accounts: OPAQUE everywhere, passkeys where they work (chosen)

* Good, because OPAQUE never reveals the password to the server, runs in the shared Rust core, and so works the same on the website, Electron and Android.
* Good, because both are standards (RFC 9807; W3C WebAuthn) with maintained Rust crates.
* Bad, because a password can still be phished or guessed offline from a stolen database; passkeys, where they work, avoid both.

### Accounts: passkeys as the primary login

* Good, because passkeys resist phishing and leave nothing to guess.
* Bad, because a passkey is bound to the domain of the page that creates it, and the packaged Electron and Android apps, the clients where the encryption guarantee holds, do not load from the self-hoster's domain; until the spike shows a working route in both, passkeys cannot be the only way in.

### Accounts: Argon2id-hashed passwords

* Good, because it is the simplest well-understood option.
* Bad, because the server sees each password at login, so a compromised server can collect them.

### Accounts: external OIDC provider only

* Good for organisations that already run one; worth adding later as an option.
* Bad as the only way in, because a single self-hoster would have to run a second service just to log in.

### Database: PostgreSQL 18 (chosen) vs SQLite

* PostgreSQL is mature and concurrent, serves several app-server processes, and has a clear scaling path (replicas, partitioning).
* SQLite would remove one container, but its single writer limits concurrent delivery and it does not serve several server processes (driver 3).
* A document store adds nothing: the data is relational, and message payloads are opaque ciphertext.

### Client UI: TypeScript + React (chosen) vs Svelte or Solid vs Flutter

* React has LiveKit's maintained component library (`@livekit/components-react` 2.9), the largest ecosystem for Electron and Capacitor, and React 19.3 is current.
* Svelte and Solid produce smaller, faster pages, but LiveKit's official UI components are React's; either would mean building call UI from scratch.
* Flutter would give one codebase for many platforms, but its web output is canvas-rendered, with weaker accessibility and larger downloads, and web is the owner's first platform.

### Desktop shell: Electron (chosen) vs Tauri

* Electron bundles Chromium, so WebRTC and encoded transforms behave on every desktop as in Chrome. Electron 45.6 was released 2026-12-08.
* Tauri apps are much smaller, but Tauri uses WebKitGTK on Linux, which ships without WebRTC unless rebuilt with it enabled (Tauri discussion #8426, latest report April 2025), so Linux desktop calls would not work.

### Android shell: Capacitor (chosen) vs React Native

* Capacitor (9.1, 2026-12-07) runs the same web app in Android's Chromium-based WebView, so the call and encryption code is the code already proven on the web; only a small Kotlin plugin is native.
* React Native (0.88) with `@livekit/react-native` (3.2) gives native call handling, but it is a second UI codebase, its E2EE manager is marked experimental, and its key-provider API is not documented beyond a type name; the Rust core would need a separate native binding.
* Tauri 2 also targets Android with the same system WebView and is Rust-based, but it would share no shell code with the Electron desktop app and has a smaller plugin ecosystem for call handling and push than Capacitor; the same WebView questions (assumption 2) apply to it.
* React Native becomes the better choice if the spike shows Android's WebView cannot keep a call alive with the screen off, or cannot run encoded transforms.

### Client crypto core: Rust compiled to WebAssembly (chosen) vs ts-mls

* One Rust crate serves server and clients, and OpenMLS offers the post-quantum ciphersuite.
* ts-mls (2.0, 2026-11-30) is a native TypeScript MLS implementation with no WebAssembly step, and is the fallback if OpenMLS's untested wasm build fails; its ciphersuites would then decide whether item 1's post-quantum choice survives.

### Packaging: Docker Compose + Caddy (chosen) vs Helm first

* Compose runs on any single host with Docker or Podman, where most self-hosters start; Caddy obtains and renews certificates with no setup.
* Helm suits clusters, which most self-hosters do not run; it can be added later from the same images.

## More Information

Assumptions whose failure reopens this record:

1. OpenMLS's WebAssembly build (built but not tested in its CI) works and performs acceptably in a Web Worker. If not, the client core moves to ts-mls, and its ciphersuites must include the one item 1 chose, or every conversation falls back to the classical suite.
2. Android's WebView supports the encoded-transform API and, with the Kotlin plugin's foreground service, keeps a call running with the screen off. If not, the Android client moves to React Native.
3. LiveKit stays Apache-2.0 and maintained. If its licence or support changes, mediasoup is the fallback, at the cost of building room management and scaling.
4. Post-quantum protection: OpenMLS's X-Wing ciphersuite uses a pre-standard code point (0x004D), and an MLS group keeps its ciphersuite for life. Existing groups therefore depend on OpenMLS keeping that code point after draft-ietf-mls-pq-ciphersuites is final; if it drops it, or the final suite uses a different KEM, a new record decides re-establishing those groups on the final suite.
5. iOS is out of scope. If it is added, Capacitor and Electron both still apply (Capacitor targets iOS), but iOS's WebKit audio behaviour in the background needs its own spike.
6. LiveKit's multi-node mode, documented against Redis, runs on Valkey 9 (a Redis-protocol fork). If it does not, LiveKit gets its own Redis and NATS is weighed again for fan-out.

Sources (read 2026-12-09 unless marked):

* MLS protocol, RFC 9420: https://www.rfc-editor.org/rfc/rfc9420
* MLS architecture, RFC 9750: https://www.rfc-editor.org/rfc/rfc9750
* SFrame, RFC 9605 §5.2 (MLS key management, August 2024): https://www.rfc-editor.org/rfc/rfc9605.html
* OPAQUE, RFC 9807 (July 2025; offline attack after server compromise, no precomputation): https://www.rfc-editor.org/rfc/rfc9807.html
* OpenMLS 0.9.2 README (`js` feature, wasm32 built in CI, untested): https://docs.rs/crate/openmls/latest/source/README.md
* OpenMLS X-Wing ciphersuite: https://pereq.eu/blog/pq-openmls/
* MLS post-quantum ciphersuites draft (revision 06, July 2026): https://www.ietf.org/archive/id/draft-ietf-mls-pq-ciphersuites-06.html
* mls-rs: https://github.com/awslabs/mls-rs
* Wire core-crypto builds on OpenMLS: https://wireapp.github.io/core-crypto/CHANGELOG.html
* Discord DAVE protocol: https://daveprotocol.com/ and https://discord.com/blog/every-voice-and-video-call-on-discord-is-now-end-to-end-encrypted (18 May 2026)
* LiveKit releases: https://github.com/livekit/livekit/releases (1.13.10, 14 Oct 2026)
* LiveKit encryption: https://docs.livekit.io/transport/encryption/ and https://docs.livekit.io/transport/encryption/start/
* LiveKit self-hosting (embedded TURN, ports, Redis): https://docs.livekit.io/transport/self-hosting/deployment/
* LiveKit React Native E2EE manager (experimental): https://docs.livekit.io/reference/client-sdk-react-native/classes/RNE2EEManager.html
* OpenTalk on LiveKit (15 April 2025): https://opentalk.eu/en/news/webrtc-upgrade-opentalk-switches-livekit
* Open-source media server licences: https://webrtc.ventures/2026/06/open-source-webrtc-media-servers/
* Encoded transform support: https://caniuse.com/mdn-api_rtcrtpscripttransform
* Tauri on Linux, WebRTC in WebKitGTK: https://github.com/tauri-apps/tauri/discussions/8426
* libsignal (AGPL-3.0, use outside Signal unsupported): https://github.com/signalapp/libsignal
* MLS in Matrix status: https://arewemlsyet.com/
* Valkey 9.0: https://www.linuxfoundation.org/press/valkey-9.0-delivers-performance-and-resiliency-for-real-time-workloads
* PostgreSQL 18 release (2025-09-25): https://www.postgresql.org/docs/release/18/
* Package versions: crates.io (mediasoup 0.36.0, str0m 0.26.0 (README: bandwidth estimation, simulcast, SFU example), openmls 0.9.2, mls-rs 0.58.0, axum 0.8.9, tokio 1.54.1, sqlx 0.9.1, webauthn-rs 0.6.2, opaque-ke 4.0.1, livekit-api 0.12.1, vodozemac 0.12.0, wasm-bindgen 0.2.130) and npm (livekit-client 2.26.3, @livekit/components-react 2.9.26, @livekit/react-native 3.2.0, react 19.3.1, vite 8.4.2, electron 45.6.2, @capacitor/core and @capacitor/android 9.1.1, react-native 0.88.2, ts-mls 2.0.0)
