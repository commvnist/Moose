---
status: accepted
date: 2026-12-25
decision-makers: Nick (project owner)
---

# Asking, instead of pausing, while nobody in charge is seen

## Context and Problem Statement

A server can hide that a member was removed, and that member then goes on reading. Records 0003 and 0004 bound this to 7 days: where neither the owner nor two other moderators were seen for that long, sending paused in channels @everyone can't view and in groups. In use, an owner is away on holiday far more often than a server hides something, and everybody in a group of three had to wait or start another one. Nobody could say "I know, send it".

## Decision Drivers

- D1. A group goes on without its owner.
- D2. What a hidden removal costs stays bounded for whoever wants that, and is said to everybody else.
- D3. Tampering that is found still stops sending.
- D4. Nobody is asked where the answer changes nothing.

## Considered Options

1. Ask each person once, and send as they say until somebody in charge is seen.
2. Keep the pause.
3. Warn only.

## Decision Outcome

Chosen: option 1. Option 2 fails D1. Option 3 would send to someone removed without anybody having decided so.

- After 7 days without the owner or two other moderators, what a person writes in such a channel or group waits, and the app asks once: "Send anyway" or "Send when they are back". The first holds for that channel until somebody in charge is seen, and for 7 days at most: then it is asked once again, so an owner on a long holiday costs one tap a week. What waits goes by itself when they are seen.
- Where nobody but the person and the owner reads, there is nobody who could have been removed, and nothing is asked.
- The owner is never asked: they are there. A moderator is, unless the owner or two others were seen, as their own presence doesn't tell whether the one other who was seen has been removed.
- Not known yet isn't not seen: until the server has given the log and what it stored of who was seen, however long that takes and also where it answers with an error, or after the device slept, what is written there waits quietly and nobody is asked. A server that never answers so gets nothing sent; after ten seconds the message says what it waits for, and can be removed.
- The warning after 24 hours is in the details only.
- "Never send while nobody in charge has been seen for a week, and warn after a day", under the stricter choices, keeps the pause of before.
- A server caught hiding changes still stops sending, whatever was answered.

### Consequences

- Good: a group of any size goes on while its owner is away.
- Bad: whoever sends anyway may write to someone removed whose removal the server hides, for a week with each answer. The question says so.

### Confirmation

Tests against a running server for groups, communities and conversations of two (`crates/server/tests/client.rs`), and browser tests with groups of 2, 3 and 5 whose owner is away for 9 days.
