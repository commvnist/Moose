---
status: accepted
date: 2026-12-25
decision-makers: project owner
---

# Finding swapped keys without comparing numbers

> **Accounts are chains of steps since 0.19.0.** An account has an id that never changes ([record 0030](0030-an-account-is-a-chain-of-steps.md)), so there is no statement of a new key to read and no doubt between two keys of one person. An app goes on only by steps that follow on what it knows of an account, and says so once where what it hears doesn't go together with that. A friend link holds the account's id, and a safety number compares two of them. What follows on key changes is how it was.

> **Parts removed since 0.19.0.** The statement is read at the person's home only where the device deals with that server anyway, no longer through one's own home. What follows on these is how it was.

> **An account belongs to one server since 0.19.0.** Every friend is on the same server as the person, and nobody moves ([record 0025](0025-an-account-belongs-to-one-server.md)). No member has a key of their own for one community, and no message carries a profile ([record 0028](0028-a-member-is-who-the-log-names.md)). What follows on these, on other servers and on moves is how it was.

> **Nobody is looked up by a name since 0.19.0.** People are asked for by the id of their account, so a server can't answer with another one. A friend link is `https://{home}/friend#{account id}`, with what to call the person after it.

## Context and Problem Statement

An app learns someone's identity key from their home server (record 0002). A home that answered with a key of its own could pose as that person to whoever looks them up. Only a safety number compared by hand found that out, and hardly anybody compares one. How does an app find it out by itself, without alarming people when somebody changes their keys, moves home or is away?

## Decision Drivers

- D1. A real difference is told of; an honest key change, recovery-key change or move never is.
- D2. Nobody learns whom somebody knows: no server, no friend, no stranger.
- D3. Nobody is asked what they can't know.
- D4. What a stranger or a friend claims never changes a key, a mark or what is sent.
- D5. No key held by a server settles anything.

## Considered Options

1. Hold every source an app already has against the others, and tell of a difference.
2. A public log of keys that everybody audits.
3. Mark a contact as verified once enough sources agree.
4. Friends' apps tell each other of a key that differs.

## Decision Outcome

Chosen: option 1. It needs no new party, says nothing to anybody while all is well, and catches a home that lies about anyone who takes part anywhere else. Option 2 needs an operator and watchers that self-hosted servers don't have. Option 3 would say more than was checked. Option 4 would find more only where the friend told has met neither key, and whatever makes an app tell, or stay silent, shows whom its person knows: anyone could claim an address and see who answers.

- **What is compared.** What a home answers, what the account goes by for a friend (the *pin*: their identity key, with the recovery key and the signed changes of recovery key their document carried), and what members say of themselves in the documents their own devices signed, in the log or in the profiles their texts carry. A profile leaves out the changes of recovery key, so that no text is longer for them: where two keys differ, the app takes them from the document that the home of the address has for that very key, and as long as the home gives no answer it says of nobody that they differ. A document of neither key is no answer either. Somebody whom a text names under a member key that the log binds to another isn't compared with anybody's friend: the home is asked only whether signed changes of keys lead there from the one who counted (record 0006). It is compared where it matters to this person: for a friend, for the other person in a direct chat, and for somebody they are about to add or to verify, friends or not. The account's own friend counts before anything else. All of it happens on the device, and nobody is told what was found.
- **What settles a difference.** Only the person's recovery key: the statement that replaced a key (record 0002) has to verify under the recovery key held with the pin, followed key by key through at most 8 changes, taking the changes of recovery key at each step. A document proves only that whoever holds its key says so, so one that vouches for itself settles nothing, nor does a log that moved a member, as whoever held the old key could have founded it. A friend is followed to a new key by the same rule, also at a home they moved to meanwhile.
- **Where the statement is read.** At `/.well-known/moose/rotation/{key}` of the person's home, or of one they left, through one's own home where the device doesn't deal with that server (`GET /v1/account/elsewhere/{domain}/rotation/{key}`, answered with 204 where there is none, so that an older home isn't taken for one that says so).
- **When it is told.** A home's answer is read again past every cache first. Where a home gives no answer about the statement, the app goes on asking and says nothing for 3 days; after that, one more try that fails is told of, so that a home can't keep it quiet by failing. The 3 days count for the address and who the word is from, not for the key: naming another key each time, or the right one again, doesn't end them. One notice stands for an address at a time, where the word of the person's home takes the place of a member's, and one member key causes 3 open ones at most. What is answered of a member's word is told of again if the home gives the same key. An address that is nobody's this person deals with causes none. It blocks nothing and shows both safety numbers, whose word each is, and what to do for each.
- **Adding somebody** stops before anything is sent where the answer goes against what is known, and the person decides, for the key they were asked about and no other.
- **Friend links** (`https://{home}/friend#{name}.{identity key}`) hold the whole key in the fragment, which no request carries. An answer with another key is refused, with no way past it, as asking for a new link costs little. A link from before a move works while the old home still has the person's document. It doesn't mark anyone as verified: the app can't know how the link came.

### Consequences

- Good: a home that gives false keys for someone is found out by everybody who shares a community or conversation with them, knew them as a friend before, or has their friend link.
- Good: nothing is ever sent about it.
- Bad: a home that lies to one person about somebody they share no place with isn't found out, though others may know the right key: they aren't told. Friend links and safety numbers remain for that.
- Bad: a home that lied to everyone from the start wins where the person is known by lookups there alone. Safety numbers remain for that.
- Bad: a member who claims another's address causes a notice at that person's friends. It is true, and it stands once.
- Bad: a friend whose device kept no recovery key for them, one from before 0.16, is compared only once an answer or a member names the key this account knows.

### Confirmation

Core tests for the rule, in every order of up to three changes and with a stolen old key (`identity/held.rs`); tests of what is told and when (`web/tests/key-checks.spec.ts`); browser tests with a home that gives false keys, against a shared community, a friend and a friend link, and with an honest key change that stays silent.
