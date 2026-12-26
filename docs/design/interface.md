# The interface's design language

**Nothing moves unless you moved it. Colour always means something.** The rest of this page follows from those two lines, and holds on every screen of the web, desktop and Android apps.

Every size, space, corner, shadow, colour and time is in `web/src/tokens.css`, and nowhere else. The setup page (`desktop/src/setup`, which the Android app shows too) and the desktop app's screen picker (`desktop/src/picker`) load copies of it. `npm run check` in `web` fails on a style with a value of its own, and on a copy that differs; `node scripts/styles.mjs --write` makes the copies again. The shared parts are in `web/src/ui`: use them before writing another.

## What goes where

**What a thing is goes at the left; what can be done about it goes at the right.** The buttons, lists and switches at the right of a dialog form one column: they end at the same edge, and its buttons are equally wide whatever their words (`--action`). Deleting is done in that column too.

On a phone the same column holds. The buttons that end a form share the full width instead.

In the sidebar, every leading icon is centred on one line and every count or button at a row's end on another (`--edge`, `--slot`).

| To show | Use | Where |
|---|---|---|
| Something to fill in, or details of one thing | `Dialog` | The middle, drawn at the page's root whoever opens it |
| Settings, yours or a community's or channel's | `SettingsSurface` | The same frame each time: sections at the left, one at the right. It keeps its size. On a phone it fills the screen, the list first, then a section with a back arrow |
| A few things to pick from, or more about what was pressed | `Popover` | Beside what opened it, on the side with room |
| What is wrong now: offline, a server gone | A banner (`.banner`) | Under the page's header. Plain, with no filled button |
| What stands until something ends it: a question about a sign-in, a move, a full disk | `useNotice` (`notices.ts`) | One at a time over the app, in the order of `ORDER`: what is stopped or lost now, then what only the person can answer, then tips. All of them, on the page Privacy and security |
| What is left to set up | The card at the foot of the lists (`Setup.tsx`) | Never over a conversation |

## What a button's look means

| Look | Meaning |
|---|---|
| Filled, accent colour (`primary`) | Finishes what the screen was opened for. A dialog or form has at most one at a time, and it comes last. |
| Outlined | Anything else that can be done here: optional, or one step of several. The button beside a field, and the buttons of each row in a list, are outlined. |
| Outlined, red (`danger`) | Takes something away for good. It stands alone, at the foot of what it ends. In rows the same button is plain, since a column of red says nothing. |
| Icon alone | A tool used often, in a place too tight for words. It has a tooltip and an accessible name. |
| Text alone (`link`) | Another way to do the same thing. |

A label ends in "…" when the button opens something that asks for more. While a button works, its words say so ("Saving…") and its width stays.

## How things end

**What asks for something ends in Cancel, then its main button** (`FormEnd`), named for what it does ("Create channel"). Cancel changes nothing. The two are equally wide, in a dialog as wide as the column above them; on a phone they share the width. While the work runs Cancel waits too, unless it can stop it, as when joining.

- Once there is nothing left to ask, it ends in "Done" alone.
- Settings show "Undo changes" and "Save" at the frame's foot once something in the section changed, without moving anything. Closing before that asks.
- What stays open while things are changed in it, such as a member's details or a list, is closed with its cross. A form within it ends in its own button.
- Picking from a list, where the pick is the answer, needs neither.

A card that takes the whole screen (`Centered` in `ui/Card.tsx`, `card.css`) follows the same order, its buttons sharing its width, with the mark above its title and everything in it 44 high. It is the one card for signing in, an invite, a locked device and an error, and the setup page is built from a copy of the same sheet.

## Asking first

A list ends in the button that adds to it ("New role…", `Add`), which gives way to the form. No list begins with an empty form or a button that can't be pressed.

What takes something away from someone asks first (`ask`). The title names the act and the thing ("Remove Sam from Book club?"), the line under it says what follows, and the button repeats the verb. "Cancel" is chosen when it opens. The browser's own boxes are never used. What is easily put back doesn't ask.

## Which control to use

| To let someone | Use |
|---|---|
| Turn something on or off, at once | A switch, at the right |
| Pick any of several, as part of a form | Tick boxes |
| Pick one of two to four short options | The pills (`Choice`) |
| Pick one of many, or of options that change | A list (`select`) |
| Pick one of a few options that need explaining | Radio buttons, each with its explanation |

A form with a button changes nothing until the button is pressed, and everything in the form is saved by that one button. What applies at once is kept out of the form, below a line.

## Names and sections

Every field and group of choices is named above it, in the same style. A name is never set into a border. A new part of a dialog starts with a line and a heading in sentence case; small capitals are for headings over lists.

A mark belongs to the word before it, so "verified" follows a name, never "Online", and is said once to a screen.

A row whose effect isn't plain from its name says what will happen in the line under it ("Its messages go with it.").

Names people chose can be long. In a list, a header or a button they are cut with "…", and the whole name is in a tooltip or one press away; in a title or a question they wrap. A count, a mark or a button beside a name never gives way to it. In the bar over a conversation everything else gives way first: the topic, the word "Encrypted", the lock, which is always so, and then the names of bots or how someone is. Where the name and the buttons alone don't fit beside each other, the buttons go on a line of their own, together. No layout rests on the length of a word, the app's name included, which the code takes from `name.ts` (`name.js` in the desktop app).

## Type

| Token | For |
|---|---|
| `--text-xs` | Times, counts, headings over lists |
| `--text-sm` | Explanations, quotes, notices |
| `--text-md` | Messages, controls, names: the base |
| `--text-lg` | Titles of dialogs, and fields under a finger |
| `--text-xl` | A settings section, an empty page |
| `--text-2xl` | A card that fills the screen |

Each has a line of its name. 400 is for text, 500 for controls, 600 for names and titles. Sizes are in rem, so they follow the browser's text size and the one chosen under Settings › Appearance. At twice the size nothing is cut off: things wrap, then stack.

## Space, corners, heights

- 2, 4 and 8 within a thing; 12 and 16 between things; 24 and up between sections.
- Corners: 6 for chips, 8 for buttons and fields, 12 for cards, dialogs and panels, round for people and counts.
- What is pressed is 28 high in rows, 36 elsewhere, and 44 under a finger, whatever it looks like. `@media (pointer: coarse)` in `ui.css` sees to it.
- Icons are 16 in rows and 20 in bars.
- A list is dense, a form is open: rows follow each other closely, fields have 12 to 16 between them.

## Colour

| Colour | Means |
|---|---|
| `accent` | The one main action, and where the keyboard is. `accent-strong`: a link |
| `chosen` | Open, on or picked. Never a notice |
| `danger` | It takes away, or it failed |
| `warning` | Something isn't as it should be, or you were mentioned |
| `success` | It went well: connected, allowed |
| `alert` | Something waits for you: unread counts. One mark to a thing, a count where it can be counted, else a dot |
| `muted` | Second in importance: times, hints, counts of what doesn't wait |
| `control` | The edge of what can be filled in. `line` only divides |

What is always so has no colour. A colour never says something alone: a word, an icon or a shape says it too. Text has 4.5:1 on its ground, edges of controls 3:1, in both themes; high contrast modes keep what is chosen apart.

Grounds say how near a thing is: `sunken` (the rail, code), `surface` (lists, banners), `canvas` (the page), `raised` (dialogs, panels). Only what floats has a shadow (`--shadow-overlay`), and in dark a line as well.

The one exception is the mark of someone's state at the lower right of their picture (`StatusMark`), which has the colours people know from elsewhere: online a green disc (`success`), away a yellow crescent (`state-away`), do not disturb a red disc with a bar cut out (`state-dnd`), offline a grey ring (`muted`). Each has a shape of its own, so the colour never says it alone, and 3:1 on its ground. It shows in lists of people, on direct chats, on someone's card and on your own picture, never in messages, calls or groups' rows, and not where their state isn't known.

A person without a picture has one of nine fills, the same everywhere (`Avatar`). A role's colour is a bar before its name (`RoleTag`), never without the name and never on a person. Round marks at the end of a row say that something waits, so nothing else is one.

## Name and mark

The name people read is `APP` (`web/src/name.ts`, `desktop/src/name.js`). Let it wrap like any word, and don't count on its length or its capital. What is stored, signed or sent keeps names of its own (`web/scripts/kept.mjs`).

The mark stands for the app, not for a place in it: on the sign-in and setup pages, on icons and on notifications. The button that goes home has a house. It is white on one flat indigo, the same in both themes, or one colour alone where the system asks for that. Change it only in `web/mark.svg`, then run `npm run mark`.

## Motion

100 ms for hover and press, 160 for panels, 240 for dialogs. Nothing in a conversation moves by itself. With reduced motion asked for, nothing moves at all.

## Focus, keyboard, pointer

- A dialog starts in its first field, and one to be read first on itself; a question starts on "Cancel". With a finger, no keyboard opens unasked.
- Closing gives focus back to what opened it. Escape and the system's back close the top layer only (`useBack`).
- With nothing on top, back returns to the place shown before (`usePlace`). Where there is room for one pane, it returns to the list instead: a channel lies over its list there.
- Focus always shows: a ring, or a field's accent edge.
- What shows under the pointer has another way for fingers and keys, and hover styles stand in `@media (hover: hover)`.

## The messages

- **What is being read stays where it is**, whatever comes, goes or changes size around it. The list sees to it (`log/Log.tsx`): a row may have any height and change it, but nothing else writes the scroll position or a row's place.
- What comes late has its room from the start. A picture's comes sealed with the file and is another person's word, so it is held to a fixed box (`pictures.ts`).
- Only rows near the screen are on the page. What must be found, counted or copied comes from the messages, not from the page.
- A message shows as Enter is pressed, and as sent only once the server has it. One that won't go keeps its words, with "Try again" and "Remove".
- The messages are one stop of the Tab key: up and down between them, right or Enter into one, Escape back to the field. What can be done with a message is on the one in use: over its corner with a pointer, and under a finger in the row itself, below the words, which grows downwards and holds still above.
- A row draws again only when it shows something else: what it is given stays the same object until then.
- A button that ends a message (editing one, or one not sent) stands at the right of the words, small, in the order of a form.
- What people wrote never draws outside its own place: text clips (`overflow: clip`), and names go through `legible` (`web/src/legible.ts`), which takes out marks that turn the writing direction and shortens stacked accents.
- The last message ends 16 above the list's edge, and the list 8 above whatever follows it: the field, a notice or the files to send. "Jump to present" has a line of its own between them, so it covers nothing.

## Saying how things stand

| State | What to do |
|---|---|
| Working | The button says so and holds. A page that waits says for what |
| Failed | `Notice kind="error"` beside what failed: what happened, then what to do. What was typed stays |
| Not as it should be | `Notice kind="warning"` |
| Still to come, as a name whose key this device lacks | A grey bar (`NameHere`), and one line that says what brings it |
| How the account is protected | The first line of Privacy and security (`protection.ts`): "You're protected", or the one thing to do, or what couldn't be checked. Never the first while anything is unknown |
| Done, and the screen doesn't show it | `say("…")`, for a moment at the window's foot |
| Nothing here yet | One line: what will be here, and how to start |
| Offline | One line over the messages, which moves nothing. Reading and writing go on, and what is written waits with a clock; what can't be done is off, with the reason |

Nothing is reported twice, and what was so already when a screen opened isn't announced as news.

**What a server refuses is said in its own sentence.** Where it sent none, `refusal.ts` says who can't be reached and what to do next (`refusalOf`, or `noAnswer` where only a status is left). No status number and no code is ever shown: they go to the console. A server's sentence names the next step too, and says to ask the server's owner for what only they can change.

A server writes how long to wait with `wait.rs` in `crates/core`, at the end of "Try again …": "in a moment" below five seconds, then seconds, then about so many minutes or hours, rounded up so that nobody tries too soon.

## Words

Plain, short, in sentence case, with "you" for the person. Say what happens, not how.

| Say | For | Not |
|---|---|---|
| Community | The place with people and channels | Server, guild |
| Server | The machine, and its address | Instance |
| Remove, Ban | Take someone out; keep them out | Kick |
| Delete | It is gone for everyone | Remove |
| Leave | Go yourself | Quit |
| Save | Keep what was changed | Save changes, Apply, OK |
| Direct message, group | Conversations outside a community | DM, chat |

Times are written by `dates.ts`, in the reader's own format: the hour if it is today, the date with it otherwise, the hour alone under a divider that names the day. The whole of it is in the tooltip and is what a screen reader says.

What a permission is called, and the line that explains it, is in `permissions.ts`.

What people write may run from right to left. It belongs in an element with `dir="auto"`, names included, and styles say `start` and `end` for what should turn with it.

## Calls

**The call's bar says what is happening**, at the foot of the list, or above what is open on a phone. It is shown from the press that starts or joins a call, before anything has been asked of a server.

| State | Words | A way on |
|---|---|---|
| Starting one | Calling… | Leave |
| Joining one, or a voice channel | Connecting… | Leave |
| In it, and able to be heard | Connected | The controls, and "Devices and connection" |
| The connection broke | Reconnecting…, then the try and how many there are, until people can hear each other again | Leave |
| A group's call nobody joined in its ring | No answer yet | Wait, or leave |
| The other person declined, or didn't come | "Dov declined", "Dov didn't answer" | Call again |
| It never connected | The call couldn't connect, and why | Try again |
| It was lost for good | The call was cut off | Join again |
| Someone took this member out | You're no longer in the call | Close |

A call that ended by itself stays in the bar until it is closed or another starts. One its own caller leaves just goes.

**Mute and deafen work in every state**, at once, and hold through whatever the connection does next.

**A ring lasts a minute.** Its caller waits 15 seconds more, for someone who answers at the last moment, and for as long as someone is on their way in.

**One place at a time offers to call or join.** While the bar offers the way back to a conversation's call, its header shows no "Call" or "Join" and its log no "Call back"; while a call rings, its card alone offers to answer. A call under way is joined from the header. Otherwise the newest line of a call offers to call back; older ones are history. A line is as high with its button as without.

**A ringing call's card keeps clear of what is being done.** It stands above the composer, or above a call's controls where those fill the window, by the gap it has from the window's edge, and follows them as they grow. It takes no focus and moves nothing else.

**What was shown before a drop stays off after it.** When a call comes back by itself, the bar says that the camera or the shared screen is off, with one press to turn it on again. Neither starts by itself.

**A call nobody answered leaves a line in its conversation**, which counts as unread for those it rang for. It is an ordinary encrypted message marked as a call's (`Text.call`), and an app that doesn't know the mark shows its words. The server isn't told what it is, though it can guess from its timing, since it sees who joins and leaves a call. The mark is only its sender's word: a message that says or carries more than the note, or stands anywhere but in a conversation, shows as the message it is. The caller's app sends it, so none is left if that app is closed while it rings. Someone who declines a direct call tells its caller the same way, unless they are offline, since a decline sent later could end another call; declining a group's only stops the ring.

**Pictures stand above the conversation**, each person once. A shared screen is large, with everyone else in a strip; without one, all are the same size. A press on a picture makes it large, and a press on the large one makes all the same size again. They can be hidden, or fill the window. On a phone they give way to the bar while a message is being written; on its side, they stand beside the conversation. While nobody shows a picture, people are listed by name.

Each part of the screen that shows the call reads only what it needs through `useCall` (`web/src/calls/live.ts`), so a change to one person draws that person alone.

## Questions to ask of a screen

1. What did someone open this for, and does exactly one filled button finish it?
2. When does each change take effect, and can that be told by looking?
3. Do two things that work the same way look the same, and two that don't look different?
4. Does anything move or change size because a word is long, or a section is chosen?
5. Can what exists be told from what is being added?
6. Does it hold with a long name, with nothing in it, with an error, offline, in dark, at 360 pixels wide, and with text twice as large?
7. Can it be used with the keyboard alone, and with a thumb?
8. What could be taken away?
