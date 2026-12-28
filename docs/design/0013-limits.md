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
| Signed-in connections | 32 a person; 256 an IPv4 address or IPv6 /64, 512 an IPv6 /56; 8 and 16 for people who are neither members of the community nor have an account here that an invite, the setup link or a move made, counted again as that changes | none | a person or network, its own | refused, and the app tries again |
| Copies being made | 1 a person, 2 a server; 2 for people who aren't members | 4 | a person with a slow server, others moving a conversation | waits its turn |
| Landing a moved conversation | 2 a server; 1 for files | 16 answers read at once, 8 more from slow servers; 4 files, at most 30 seconds each | a slow server, everyone moving here | waits its turn |
| Keeping copies up to date | 4 a server, 1 if it is slow; 2 a person | 16, 4 more from slow servers | a slow server, other copies | waits its turn |
| Asking other servers how far the conversations copied here got | 16 a person | 128 | a person with copies under many names nobody answers for, other copies | waits its turn |
| Reading back what a copy holds, as after a start | in turns, by person and by server | 4 | a person with thousands of copies, other copies | waits its turn |
| The log of a conversation copied here | 100,000 entries and 64 MiB; twice that once it moved here | none | another server, this one's memory | the copy isn't made, or is deleted; once the conversation moved here it is kept, and tried again each hour |
| Changes to the encryption of one channel's group of at most 40 devices, no more than two of one person counted (counted for all processes) | 10 a person, then 1 each 10 s; 30, then 1 each 5 s for those who may remove members; changes that follow somebody else's entry, such as a join, first use an allowance of their own: 20 a person, then 1 each 5 s | none | a member with a changed app, each making everyone fetch a new group | the refusal says how long, and the app tries again then |
| What one's devices tell others in a call about their keys | each device to one other 20 at once, then 2 a second; all of one's to one device 80, then 4 a second; 2,000 in all, then 200 a second; 4 KiB each (each process) | none | a member with a changed app, their own devices | the answer names whom nothing went to and how long to wait, and the app says it again then; design 0014, "Limits", has what each app takes from another |
| The same in a larger group: only changes others say they can't read, and groups started in another's place (counted for all processes) | 3 of each a person, then 1 each hour | none | a member with a changed app, each making everyone fetch a new group | the refusal says how long; somebody else's app does it |
| Key packages asked for many devices at once (each process) | 500 a request; 6,000 devices a person, then 15 a second; one-time ones as when asked one by one | none | a member's app asking again and again | asked again later |
| Files | a quarter of what is free, for people who aren't members | 3/4 of the space for conversations outside the community, a quarter of that for members only | anyone in a conversation here, the community's | refused |

## Who counts as a member when connecting

An identity costs nothing to make, and each connection may hold a request of 16 MiB. So people who are neither members nor have such an account here get 8 connections a network, where others get 256. Five things keep that worth something, since a class or an office that opens one link behind one address has to fit as well:

- **A join gives the place back once it is stored,** and only to the connection whose own identity is then a member of this server's community. A conversation doesn't count: anyone with an account may start one and is in it at once.
- **An account here counts like a member** where an invite, the setup link or a move made it. One made by open sign-up (`MOOSE_OPEN_SIGNUP`) costs a network only an hour's wait for each 3, so it counts once it is a member, as anyone does; else 8 of them would hold the 256 after less than 3 hours. Accounts made before the server recorded how count as made by invite. The server looks for the account itself, not at the home a document names, and looks again after a minute.
- **Whoever stops being either is counted again** before their next request. If no place is free, the connection closes. So joining, leaving and coming back with the next identity gets nobody more places.
- **Who is out hears why first.** The connection gets what is on its way to it, for a second, before it closes. The app of someone removed, with no conversation on that server, then comes back after 15 minutes, not at once.
- **Nothing else is given back:** 32 connections a person and 256 a network hold for everyone.

Someone with an invite link that many may use can so join with many identities and hold up to 256 connections from one address, or 512 from an IPv6 /56, as many as members who joined before could. Each identity needs a use of the link and a join in the community's log, where admins see it and can remove it or end the link. Without an invite, open sign-up included, it is 8 as before. Someone in a conversation here whose account is on another server reaches it through that server. If they connect directly, or read a community's copy here, they share the 8.

The app tries a refused join again for up to 3 minutes, at growing, uneven intervals, so a crowd doesn't come back all at once. While too many sign in, the server refuses the connection itself, which a browser can't tell from a server that is away, so the app then reads the server's card: without an answer it stops and says so.
