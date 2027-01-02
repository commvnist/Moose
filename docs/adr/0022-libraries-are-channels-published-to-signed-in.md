---
status: accepted
date: 2027-01-01
decision-makers: project owner
---

# Libraries are channels, published to signed in

## Context and Problem Statement

A community wants a lasting place for releases and documents, with versions, that stays end-to-end encrypted. Where are they kept, who can be told apart by the server as they publish, and how are the files of one release held together?

## Decision Drivers

- D1. Names, notes and contents stay unreadable to the server.
- D2. No second system of keys to write, review and recover.
- D3. A release is published, and deleted, as a whole.
- D4. The server can keep limits, and what it learns for that is said.

## Considered Options

1. A flag on text channels, as forums have.
2. Entries in the community's signed log.
3. A file store with its own encryption.

For uploading: signed in, or without saying who, paid with one anonymous token for each MiB. For a release of many files: a set the server knows, or several hidden messages of ten files each.

## Decision Outcome

**A library is a text channel with a flag.** An item is a top-level message and a version is a message in its thread, so encryption, history for new members, paging and deletion work as they do for forums. Entries in the log would let the server read names and versions unless each were sealed, and every release would lengthen what every member's app replays. A store of its own would need a second system of keys.

**Publishing is signed in.** A file of 2 GB would take 2,000 tokens. Library uploads and the messages that publish are sent signed in instead: the server learns which member publishes, when, how many files and of what sizes, and not their names, notes or contents. Downloads are as for any file.

**Files are held in sets.** An app opens a set for an item, uploads into it, and one message names it: all its files hang on that message, or none does. So nobody sees half a release, it is deleted as one, and the server can refuse a file over the limit before it is sent. Several messages of ten files each would need nothing new of the server, but it could keep no limit, and apps would have to piece together what was cut off or half deleted.

**Apps keep a ceiling of their own.** The server's owner sets how many files a release holds. Apps show and hold 1,000 at most whatever a server lets through, and bound every name, reason and list another app wrote, so that a dishonest server or member can't have them gather without end.

### Consequences

- The server learns which messages are versions of one item, how many there are, which files are one version's, and their padded sizes.
- The list of a version's files, with names and keys, is sealed in its message, or where it is too long for one, in a sealed file of the same set. An app fetches that when the version is opened.
- An app can't tell whether someone could publish at the time they did, only whether they can now, and says so beside versions of those who can't.
- A publication that broke off can go on only on the device that began it, which alone has the keys of what is up.
- Files are published byte for byte as chosen, so that their SHA-256 is the publisher's: what a photo or document says of its author stays in it.

### Publishing without a name (2027-01-02)

Publishing no longer goes signed in. What made it too dear was a token for each MiB; a library's are for 64 MiB each, so 2 GB take about 30. The rest of the decision stands. How it goes:

- **Tokens.** A `PUBLISH` token opens a set and `UPLOAD_LARGE` tokens pay for its files, each for one library channel, given only to who may publish there and charged to the same hourly limit as before. What a set's tokens paid for and its files don't use stays with the set. The message that publishes is sent as any text with files is.
- **A set belongs to who knows its secret.** The app draws the secret from the account secret and the set's id; the server keeps a hash. So any of a person's devices finds their open sets and can delete them, also after the account's secrets were renewed, and nobody else can. Files are added to a version by showing what deletes it.
- **A pass beside every secret.** Whoever asks about a set or uploads into it also shows a pass of that channel, so somebody who was removed can do nothing with the secrets they still know.
- **Three open sets, by places.** Counting a person's sets would take a name. Instead each person gets three tokens a week that aren't spent but held: an open set holds one of this week's and the same one of last week's, and lets them go when it ends. Each of a person's devices asks for them with the same words, drawn from the account secret, and the server answers one set of words a week. As no set is older than a week, all sets somebody has open hold a place of one same week, so there are never more than three, over the turn of a week too.
- **No way back.** Where a server gives no tokens, the app says so and publishes nothing; it never falls back to signed in. In slow mode the message that publishes goes signed in, as every text there, and is stored with no sender.

What it costs:

- The server can't tell whose files fill a library. The owner sees how much each library holds; a moderator deletes a version, and the log says so.
- What someone uploaded before they were banned stays until it is published or cleared; they can't publish it.
- Timing still tells much, and [what the server knows](../what-the-server-knows.md) says what. Above all the app asks for a file's tokens by name just before it uploads. It asks as files are chosen and for up to twice what they need, which blurs how much and not when. Publishing some hours after uploading would part the two better; it isn't built.
- A file is at most 45,000 MB, as its tokens have to fit in one request.
