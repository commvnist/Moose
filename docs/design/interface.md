# The interface's design language

The rules every screen of the web, desktop and Android apps follows. They share the web app's screens, and the styles that carry the rules there are in `web/src/styles.css`. Two windows are outside it and repeat those values in their own files, so a change to the rules is made there too: the page that asks for an invite or setup link (`desktop/src/setup`, which the Android app shows as well) and the desktop app's screen picker (`desktop/src/picker`).

## What goes where

**What a thing is goes at the left; what can be done about it goes at the right.** The buttons, lists and switches at the right of a dialog form one column: they end at the same edge, and its buttons are equally wide whatever their words (`--action`). Deleting is done in that column too. Its colour says it is different, not its place.

On a phone the same column holds. The buttons that end a form share the full width instead.

In the sidebar, every leading icon is centred on one line and every count or button at a row's end on another (`--edge`, `--slot`).

## What a button's look means

| Look | Meaning |
|---|---|
| Filled, accent colour (`primary`) | Finishes what the screen was opened for. A dialog, a form or a banner has at most one at a time, and it comes last. |
| Outlined | Anything else that can be done here: optional, or one step of several. The button beside a field, and the buttons of each row in a list, are outlined. |
| Outlined, red (`danger`) | Takes something away, from you or from others. It asks first. |
| Icon alone | A tool used often, in a place too tight for words. It has a tooltip and an accessible name. |
| Text alone (`link`) | Another way to do the same thing. |

A label ends in "…" when the button opens something that asks for more.

The accent colour as a tint, rather than a fill, marks what is chosen or on: the open channel, the chosen option, a switch that is on.

## How a dialog ends

**A dialog that asks for something ends in Cancel, then its main button**, named for what it does ("Create channel"). Cancel changes nothing and closes the dialog. So does each step of a dialog with several, and a form opened in place inside a larger dialog, where Cancel closes the form only. The two are equally wide; on a phone they share the width.

- Once there is nothing left to ask, it ends in "Done" alone.
- A dialog that stays open while things are changed in it, such as settings, a member's details or a list, has nothing to cancel: it is closed with its cross. A form within it ends in its own button.
- Picking from a list, where the pick is the answer, needs neither.

A card that takes the whole screen follows the same order, its buttons sharing its width.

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

A row whose effect isn't plain from its name says what will happen in the line under it ("Its messages go with it.").

## Questions to ask of a screen

1. What did someone open this for, and does exactly one filled button finish it?
2. When does each change take effect, and can that be told by looking?
3. Do two things that work the same way look the same, and two that don't look different?
4. Does anything move or change size because a word is long?
5. Can what exists be told from what is being added?
6. Does it hold with a long name, with nothing in it, with an error showing, and at 360 pixels wide?
7. What could be taken away?
