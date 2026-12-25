---
status: accepted
date: 2026-12-25
decision-makers: Nick (project owner)
---

# Finding swapped keys without comparing numbers

## Context and Problem Statement

An app learns someone's identity key from their home server (record 0002). A home that answered with a key of its own could pose as that person to whoever looks them up. Only a safety number compared by hand found that out, and hardly anybody compares one. How does an app find it out by itself, without alarming people when somebody changes their keys, moves home or is away?

## Decision Drivers

- D1. A real difference is told of; an honest key change, recovery-key change or move never is.
- D2. No server learns whom somebody knows.
- D3. Nobody is asked what they can't know.
- D4. What a stranger or a friend claims never changes a key, a mark or what is sent.
- D5. No key held by a server settles anything.

## Considered Options

1. Hold every source an app already has against the others, and tell of a difference.
2. A public log of keys that everybody audits.
3. Mark a contact as verified once enough sources agree.
4. Friends exchange digests of the keys they know.

## Decision Outcome

Chosen: option 1. It needs no new party, says nothing to anybody while all is well, and catches a home that lies about anyone who takes part anywhere else. Option 2 needs an operator and watchers that self-hosted servers don't have. Option 3 would say more than was checked. Option 4 finds nothing that option 1 doesn't, and tells friends and servers about people they never met.

- **What is compared.** What a home answers, what the account goes by for a friend (the *pin*: their identity key, with the recovery key and the signed changes of recovery key their document carried), and what members say of themselves in the documents their own devices signed, in the log or in their sealed profiles. The account's own friend counts before anything else.
- **What settles a difference.** Only the person's recovery key: the statement that replaced a key (record 0002) has to verify under the recovery key held with the pin, followed key by key through at most 8 changes, taking the changes of recovery key at each step. A document proves only that whoever holds its key says so, so one that vouches for itself settles nothing, nor does a log that moved a member, as whoever held the old key could have founded it. A friend is followed to a new key by the same rule.
- **Where the statement is read.** At `/.well-known/moose/rotation/{key}` of the person's home, or of one they left, through one's own home where the device doesn't deal with that server (`GET /v1/account/elsewhere/{domain}/rotation/{key}`, answered with 204 where there is none, so that an older home isn't taken for one that says so).
- **When it is told.** A home's answer is read again past every cache first. Where a home gives no answer about the statement, the app goes on asking and says nothing for 3 days; after that, one more try that fails is told of, so that a home can't keep it quiet by failing. One notice stands for an address at a time, and one member causes 3 at most. It blocks nothing and shows both safety numbers, whose word each is, and what to do for each.
- **Adding somebody** stops before anything is sent where the answer goes against what is known, and the person decides.
- **Friend links** (`https://{home}/friend#{name}.{identity key}`) hold the whole key in the fragment, which no request carries. An answer with another key is refused, with no way past it, as asking for a new link costs little. A link from before a move works while the old home still has the person's document. It doesn't mark anyone as verified: the app can't know how the link came.
- **Friends tell each other.** Where an app finds somebody known by another key than they show in a community, it tells the friends who are members there too, in their direct conversations (`KeyDiffers`, a control message): the community, the member, and the key and recovery key it knows. Only where this account's name may be known there already. The friend's app looks for itself and tells its person whose word it is. At most 5 a day of what one member claims, and 25 in all.

### Consequences

- Good: a home that gives false keys for someone is found out by everybody who shares a community or conversation with them, is their friend, or has their friend link.
- Good: quiet months send nothing.
- Bad: a home that lied to everyone from the start wins where the person is known by lookups there alone. Safety numbers remain for that.
- Bad: a member who claims another's address causes a notice at that person's friends. It is true, and it stands once.
- Bad: a friend who is told learns that the teller knew the person by another key, and so outside that community.
- Bad: a friend whose device kept no recovery key for them, one from before 0.16, is compared only once their home gives the key this account knows.

### Confirmation

Core tests for the rule, in every order of up to three changes and with a stolen old key (`identity/held.rs`); an engine test that a friend hears of it only in a direct conversation; tests of what is told and when (`web/tests/key-checks.spec.ts`); browser tests with a home that gives false keys, against a shared community, a friend and a friend link, and with an honest key change that stays silent.
