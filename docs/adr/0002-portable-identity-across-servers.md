---
status: accepted
date: 2026-12-09
decision-makers: Nick (project owner; chose this option on 2026-12-09; record text accepted 2026-12-13 under his standing delegation)
---

# Portable user identity across independent self-hosted servers

> **Accounts are chains of steps since 0.19.0.** There is no identity key that an account's devices share, no identity document and no device certificate. An account is a chain of signed steps with an id that never changes, kept by the server and in each community's log. Each device has only its own key, one that was taken off is never listed again, and the password or the recovery key signs every removal and every change of a way in (design 0001, "Accounts, devices and steps"). Nobody's keys change any more, so nothing is disputed. What follows on identity keys, documents, certificates, statements and disputes is how it was.

> **No addresses since 0.19.0.** Nobody is found by `name@home`. What people sign in with is between them and the server, and what they are called is sealed in each place ([record 0006](0006-reducing-what-servers-can-see.md)).

> **Passkeys removed since 0.19.0.** No passkey signs in or opens the vault any more: the password with the account code does, or the recovery key. What follows on passkeys is how it was.

> **Renewals since 0.19.0.** A removed device is answered by a new vault key, password record and account code in the same request, with the identity key as it is (design 0001, "Renewing an account"). "Change keys", which made a new identity key too, is gone from the apps. Logs still take the statements of changes made before.

> **Devices sign since 0.19.0.** The identity key signs documents and device certificates. What a person does is signed by the device they do it on, and counts while their document lists that device: changes to a community, attestations, vouches, inbox items and bot cards (design 0001).

> **No server speaks to another about a conversation.** Record 0005 had replaced item 7 and the rule of item 6 that a conversation stays on one server. Since [record 0024](0024-a-server-stands-alone.md) both hold again.

> **An account belongs to one server since 0.19.0.** It takes part on no other, moves to none, and two people write to each other only where both have one ([record 0025](0025-an-account-belongs-to-one-server.md)). The identity key, its signed document and the vault stay. What follows on other servers and on moving is how it was.

## Context and Problem Statement

Moose servers are self-hosted by different people, and the owner wants users to "join self hosted servers, and save their lists of servers", and to be "p2p friends and call/text with e2e encryption" (request, 2026-12-09). A user therefore needs one identity that works on many servers no one coordinates, friends who live on other servers, and direct messages and calls between them.

The stack record (0001) chose MLS for all messaging, LiveKit for call media, OPAQUE for passwords, and an own protocol rather than Matrix; it did not decide how identity works across servers. Whatever is chosen here is expensive to reverse: every stored account, every device credential inside every MLS group, every friend link and every saved server list will depend on it.

Terms used below. A **server** is one self-hosted Moose deployment (one domain, one Compose stack). A user's **home server** is the one server that keeps their inbox and encrypted account backup. A **community** is what the app shows as a "server": channels, roles and members; in version 1 each server hosts exactly one community.

## Decision Drivers

1. Cross-server friends, direct messages and calls, end-to-end encrypted (owner's request).
2. A user's server list follows them to every device (owner's request: "save their lists of servers").
3. No server can impersonate a user or read their messages (stack record driver 1).
4. Self-hostable by one person: no central service Moose's authors run, and nothing a small server must keep in sync with every other (stack record driver 2).
5. A user keeps their identity and friends if one server disappears or turns hostile.
6. A small protocol and attack surface (stack record driver 6).

## Considered Options

1. **Portable identity key with a home server, clients connect to each server directly** (no server-to-server protocol).
2. **Server-to-server federation**: the home server holds the account and relays to other servers on the user's behalf, as Matrix and XMPP do.
3. **A separate account on every server**, with the app storing the list of accounts.
4. **Pure peer-to-peer**: no servers for friends and DMs; devices find and reach each other directly (as Tox or Jami do).

## Decision Outcome

Chosen: option 1, **portable identity key with a home server**, because it is the only option that meets drivers 1, 2, 3 and 5 together without adding a server-to-server protocol (drivers 4 and 6).

1. **Identity.** A user's identity is an Ed25519 key pair (the *identity key*) created on their first device. Each device has its own *device key*; the identity key signs a short *device certificate* for it. Every MLS credential a device uses carries that certificate chain, so any member can check that a device belongs to the identity it claims. The identity key's public half, shown as a safety number and QR code, is what friends verify. At creation the client also makes a *recovery key*: a 32-byte seed from which the client derives an Ed25519 signing key and an X25519 key that the vault key is sealed to: an ephemeral X25519 agreement, HKDF-SHA256 whose info is the label `moose.v1 vault-wrap recovery` followed by the ephemeral and recipient public keys, then XChaCha20-Poly1305. This is an ECIES-style sealed box like HPKE's base mode, and the same construction, under its own label, seals channel keyrings (record 0003); full HPKE (RFC 9180) lost because it adds a dependency and a second AEAD for one wrapping. The format is versioned by its label, so a later move to HPKE is a new label, not a migration. Its public halves are in every identity document. The private seed is never stored in the vault or anywhere else on a server: it is shown only on the device that created it, kept there encrypted at rest and never synced, until the user saves it or for 30 days, then deleted. After that the device keeps only a copy that the account's password or passkey opens, until the user saves the key. (Amended by [record 0014](0014-getting-back-in-through-friends.md): friends the user chose can give it back to another device, which replaces it at once.) A user who never saved it can still sign in with a passkey or password, but cannot rotate a stolen identity key.
2. **Address.** A user is addressed as `name@home.example`. The home server publishes a signed *identity document* at a well-known HTTPS path: the identity public key, the recovery public key, the current device certificates, revoked devices, a version number and the user's home address, signed by the identity key. Any client or server can fetch and check it; the home server cannot forge it, only withhold it. Clients pin the recovery public key on first sight and accept a higher version only if it is signed by the current identity key and names the same recovery key; the recovery key changes only by a statement signed by the current recovery key.
3. **Home server.** The home server keeps: the identity document; the user's MLS key packages for others to start conversations; an inbox for friend requests and conversation invitations (MLS Welcome messages); and an encrypted *account vault* (identity key backup, friend list, saved server list, settings). The vault is encrypted on the client with a random vault key, which is itself wrapped by each way the user can sign in: the OPAQUE export key of a password (the default when an account is made, and the packaged apps' login), a passkey's PRF output (offered instead where the browser likely supports it: one system prompt, synced across the user's devices by their platform), and the recovery key (wrapped to its public half). The server stores ciphertext and wrapped keys only. Each device also keeps an encrypted copy of the vault, so a lost home server does not lose the account: an existing device moves home and registers a new passkey there, since passkeys are bound to the domain that created them. On the web, the app's shell is cached by a service worker so it opens at the old origin even when that server is gone, and hands the vault to the new home's page by `postMessage` once the user has registered there. Sign-in is therefore a home-server function.
4. **Joining another server.** The client proves possession of a device key certified by the identity key (a signed challenge); the server creates a local membership keyed by the identity public key. No password, no new identity. The server may fetch the identity document to show it verified, only from the URL it derives itself from the certified home address (`https://{home domain}/.well-known/moose/id/{name}`), never from a URL the client supplies, and only from a public address, with no redirects and a size cap, so a client cannot aim the server at its internal services.
5. **Saved server list.** The list lives in the account vault, so every device that unlocks the vault gets it; adding or leaving a server updates the vault. Every item holds a counter, and a sealed index holds each item's, so devices find an item the home left out or gave an older copy of, and put the newer one back. A home can still give a device that signs in with a password, a passkey or the recovery key a whole older vault, index and all, unnoticed: that device has seen nothing newer. One linked by QR code is told by the other device how far the vault had come.
6. **Friends and direct messages.** A friend request is a signed message delivered to the recipient's home-server inbox. Once accepted, a direct conversation is an MLS group hosted by one server, by default the initiator's home server; the other user's client connects to that server with its device key, exactly as when joining a community. The key a home answers with is held against what the app knows of that person already, and a friend link holds their key (record 0016). Group DMs work the same way with more members. Calls inside a direct conversation use the hosting server's LiveKit, with keys from that conversation's MLS group.
7. **No server-to-server protocol.** Servers never relay messages to each other. The only cross-server traffic is a public, read-only HTTPS fetch of identity documents and key packages, which a client can equally do itself.
8. **Moving home.** The identity key signs a new identity document naming the new home; the client re-uploads the vault there and tells friends through their existing conversations. Friends' clients accept the move because the same identity key signed it with the same pinned recovery key.
9. **"P2P" means person-to-person.** Friends talk without sharing a community; their data still passes through a server (the conversation's host), which stores and forwards ciphertext and lets messages reach a friend who is offline. Call media goes through that server's LiveKit, which also keeps each friend's IP address hidden from the other.
10. **Rotating a stolen identity key.** A rotation statement signed by the recovery key names a new identity key. Clients accept it over any document signed only by the old key, pushed to every server the user belongs to, and it is carried into each community's signed log (record 0003), where it moves the user's roles and membership to the new key and refuses the old key from then on. Because the recovery private key is never in the vault, a thief who phishes a password or steals a signed-in device gets the identity key but not the recovery key, so cannot change the pinned recovery key or pre-empt the owner's rotation. Rotation also re-keys the account: a new vault key sealed to the recovery key only, every other wrapping, passkey and password record deleted, and every home-account session ended, so nothing the thief opened holds the new identity key; the user then adds a new passkey or password. Conflicting statements signed by the same recovery key mark the identity disputed: in every community's log replay the identity deterministically loses its roles and membership, either new key may rejoin by invite, and contacts re-verify the user before DMs resume.
11. **Revoking a device.** The user's client publishes a new identity document without the device, pushes it to every server the user belongs to, and commits the device's removal from every group it is in.

### Consequences

* Good, because identity, friendships and conversations survive a server shutting down: the identity key and vault backup are the account, and a new home is one signed document away.
* Good, because no server trusts or talks to any other, so one hostile or compromised server can only affect conversations it hosts and users whose home it is, and even then cannot read content or forge identities.
* Good, because joining a new server needs no sign-up and no password, which makes "add a server" one step.
* Bad, because a client holds one connection per active server. Mitigation: a WebSocket only to servers with recent activity or an open view, and on Android one push registration per server, so each server wakes the device itself.
* Bad, because the hosting server of a DM sees that two identities talk, when, and how much, and sees the guest's IP address unless they use a proxy. This is the metadata exposure the stack record already accepts, now visible to a server that is not the guest's own.
* Bad, because an account whose passkeys, password, recovery key and signed-in devices are all lost is unrecoverable by design (a device that is left can set a new password, record 0020); synced passkeys make this rare, and the app offers to save the recovery key.
* Bad, because the identity document can be withheld by a hostile home server; friends keep working (their conversations carry the certificates already), but new contacts cannot find the user until they move home.
* Reversing it: identity keys sit inside every MLS credential and every membership row, so replacing the model means re-issuing credentials and re-establishing every conversation; it should be treated as permanent.

### Confirmation

* A test in the shared core rejects an MLS credential whose device certificate is not signed by the identity key it names, and one whose certificate has been revoked in the latest identity document.
* An end-to-end test: a user homed on server A friends a user homed on server B, they exchange messages in a DM hosted on A, and server A's database dump contains no plaintext and no private key.
* A test that moves a user's home from A to C and shows the friend on B still delivers to the moved user.
* Tests that a vault opened by password or passkey yields no recovery signing key, that conflicting rotations give "disputed", that a document naming a different recovery key is refused, and that after a recovery-signed rotation a community log refuses entries signed by the old identity key.

## Pros and Cons of the Options

### Portable identity key with a home server (chosen)

* Good, because it meets drivers 1, 2, 3 and 5, as above.
* Good, because the server side is the same code that serves communities: device-key login, MLS delivery, inbox. No second protocol.
* Bad, because of the per-server connections and DM metadata noted under Consequences.

### Server-to-server federation (Matrix, XMPP style)

* Good, because a client keeps one connection to its home server however many servers it uses, which is kinder to phone batteries.
* Good, because it is proven at scale by Matrix and XMPP.
* Bad, because every server must authenticate, trust and stay in sync with every other, a large protocol and attack surface; Matrix's state resolution is the clearest example. The IETF's MLS federation draft that would have described this for MLS expired in March 2024 (draft-ietf-mls-federation-03).
* Bad, because the home server acts for the user, so a hostile home server can join servers or send events as them unless every action is also signed by a user key, which is option 1 plus a relay.
* Bad, because the owner ruled out building on Matrix, and re-creating its federation is the largest part of Matrix.

### A separate account on every server

* Good, because it is the simplest: each server is an island and the app stores a list.
* Bad, because two people with no server in common cannot be friends or talk, which fails driver 1.
* Bad, because the server list cannot follow the user without somewhere to keep it, which is a home server again.

### Pure peer-to-peer

* Good, because no server sees who talks to whom.
* Bad, because a message to an offline friend cannot be delivered until both are online at once, phones cannot keep the background connections it needs, and NAT traversal still needs relays.
* Bad, because MLS needs one agreed order of commits per group, which a server gives simply and a peer-to-peer network does not.
* Bad, because direct connections expose each friend's IP address to the other.

## More Information

* Supersedes stack record 0001 item 9 and its reading of Moose as a single-server platform, once accepted: sign-in happens at the home server only, where an OPAQUE password is the default and the packaged apps' login, and a passkey with the PRF extension is offered instead where the browser likely supports it; either unwraps the account vault. Other servers authenticate devices by key, so neither runs there. Every other item of 0001 stands.
* OpenMLS supports joining a group by external commit and accepts proposals from external senders named in the group's `external_senders` extension (OpenMLS book, read 2026-12-09, https://latest.openmls.tech/book/); the design relies on both.
* Assumptions whose failure reopens this record:
  1. Users accept one connection per active server, and Android battery use stays acceptable with per-server push. If not, a content-free "wake" relay from hosting servers to home servers is the smallest server-to-server addition.
  2. One community per server is enough for version 1. If not, communities get their own identifier inside a server, which this record does not prevent.
