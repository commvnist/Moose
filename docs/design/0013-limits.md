# Limits on what others can use up

- **Status:** as built

A server takes requests from people and servers nobody vouched for, and what it has (places, memory, time) runs out. Each limit below says what it holds back, who could otherwise fill it to whose cost, and who gives way once it is full. A new limit gets a row here and keeps to these rules.

## Rules

1. **Say who gives way.** A limit that answers "full" to whoever comes next is a way to shut others out. Either the one who holds the most, or moves the least, gives way, or the limit is counted per network, server or person, well under the limit for all.
2. **Count by what can't be made up.** A name costs nothing, and neither does a signature by a new key. Until a request's sender is shown, count it by the network it comes from: an IPv4 address, or an IPv6 /56.
3. **Known people and servers don't wait behind strangers.** Known means a member, a server of this one's network, or a server that a community or group here has members from, moved from, or is copied by. That a server answered once isn't enough.
4. **What waits for another server has its own, smaller limit.** Such a request doesn't give way while it is worked on, so without one it would fill the places for all requests.
5. **Bound the time as well as the number,** and let a wait that failed not start over for each who asks.
6. **Say "try again", never "no",** where the same request would be fine a moment later.

## The limits, for each process

| What | Of one | In all | Who could fill it, at whose cost | When it is full |
|---|---|---|---|---|
| Requests under way | 2,000 a network | 5,000 | anyone, everyone's | the slowest ends, never one being worked on |
| Request bodies in memory | 64 MiB a network | 128 MiB | anyone, everyone's | the one holding the most for longest ends |
| Changes over 1 MiB relayed by other servers | none | 64.5 MiB | anyone, members' of other servers | those of servers not known to relay members from that network end first, then those of whoever holds the most |
| Waiting for an unknown server's card | 100 a network | 1,000 | anyone, new servers' | try again in a second |
| Waiting for a known server's card | 50 a server | 1,000 | someone using that server's name, that server's | try again in a second |
| Cards read for unknown servers | 30, then 10 a minute a network; 200, then 1 a second a wide network | 500, then 5 a second | anyone, new servers' | try again later |
| Servers asked about a call, for people with an account here or members | 10 a person, then 1 a minute; 5 waiting | 1,000 waiting | a person, their own | try again later |
| Relayed requests waiting for large answers | 100 a network | 1,000 | a member, others' of that network | try again |
| Relayed requests to join a call | 20 a server | 200 | a server with members here, members' of other servers | try again |
| Asking a new server whether its copy is ready | 4 a server | 200 | a member moving conversations, others moving one | try again |
| Linking a device | 8 a network | 1,024 | anyone, people linking | try again |
| Signing in | 32 a network | 512 | anyone, people signing in | the one waiting longest closes |
| Signed-in connections | 32 a person; 256 an IPv4 address or IPv6 /64, 512 an IPv6 /56; 8 and 16 for people who aren't members | none | a person or network, its own | refused |
| Copies being made | 1 a person, 2 a server; 2 for people who aren't members | 4 | a person with a slow server, others moving a conversation | waits its turn |
| Landing a moved conversation | 2 a server; 1 for files | 16 answers read at once, 8 more from slow servers; 4 files, at most 30 seconds each | a slow server, everyone moving here | waits its turn |
| Keeping copies up to date | 4 a server, 1 if it is slow; 2 a person | 16, 4 more from slow servers | a slow server, other copies | waits its turn |
| Files | a quarter of what is free, for people who aren't members | 3/4 of the space for conversations outside the community, a quarter of that for members only | anyone in a conversation here, the community's | refused |
