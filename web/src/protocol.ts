// Messages between the page and the worker that holds the keys. The page
// never sees a secret other than a passkey's PRF output and what the
// system's key store keeps for this device, which only the page can obtain
// and which it hands straight to the worker.

import type { Range } from "./ranges";
import type { Change } from "./changes";
import type { CleanAnswer, CleanCall } from "./cleaning";
import type { HelperEntry, HelpersRequest, HelpersScreen } from "./helpers";
import type { KeyStoreAnswer, KeyStoreCall, KeyStoreError, KeyStoreKind } from "./keyStore";
import type { PlaceEntry } from "./levels";
import type { Source } from "./keyChecks";
import type { NewChannel } from "./privateChannel";
import type { Choice, MemberStatus, OwnStatus, Presence, StatusEntry } from "./status";
import type { Strict, StrictChoice, StrictEntry } from "./strict";
import type { BlockedEntry, ConversationEntry, FriendEntry, ListEntry, MemberEntry, SearchHit, SearchResult, VerifiedEntry } from "./store";

/// How many people a group holds, as its log counts them.
export const GROUP_SIZE = 10;

/// What lets this browser make an account here: the setup link's token, an
/// invite, or, for a move, the identity another page of this account
/// handed over (`moveTake`).
/// `open`: open sign-up, where the server allows it.
export type Admission = { claimToken: string } | { inviteCode: string } | { move: true } | { open: true };

/// What a moving account's page hands the new home's page: the identity
/// and what its vault items hold, so the new home's page makes its own
/// device and vault with them.
export interface Handover {
  identitySeed: string;
  /// The identity's current document, base64url.
  document: string;
  /// When the account's keys last changed (the vault's identity item).
  changedAt?: number;
  list: ListEntry[];
  friends: FriendEntry[];
  /// Absent from a page of a release before contact verification.
  verified?: VerifiedEntry[];
  /// Absent from a page of a release before blocking.
  blocked?: BlockedEntry[];
  /// Absent from a page of a release before levels by place.
  places?: PlaceEntry[];
  status?: StatusEntry[];
  /// Absent from a page of a release before stricter choices.
  strict?: StrictEntry[];
  /// Absent from a page of a release before help from friends.
  helpers?: HelperEntry[];
  conversations: ConversationEntry[];
  /// The key the account's profile is sealed with, and the profile itself
  /// as last read, to seal again for the new address.
  profileKey?: string;
  profile?: Profile | null;
  /// Member keys (the vault's `members`), so a community the account took
  /// part in under one admits the move.
  members?: MemberEntry[];
  /// What the recovery key's holder says of the account, for its new home
  /// (the vault's `wrap/recovery/identity`), where the key was at hand.
  recoverySays?: string;
  /// `Saved.accountUnsure`, for the new home's device.
  accountUnsure?: true;
  /// Its device asks for a PIN or a passkey, which stays with that page.
  locked?: true;
  /// Notifications are on in the Android app, which shows them for the new
  /// home as well. In a browser each site is allowed them by itself.
  notify?: { text: boolean };
}

export type Request =
  /// `step`: the place this page's history entry names (steps.ts).
  /// `stays`: the person's word that they didn't sign out, where the app
  /// couldn't tell.
  | { op: "init"; step?: string; stays?: boolean }
  /// Keeps where the person is, by that step.
  | { op: "remember"; step: string; place: Spot }
  /// Opens a locked device with its PIN or password, or its passkey's
  /// PRF output (base64url) for the lock's salt.
  | { op: "unlock"; pin: string }
  | { op: "unlock"; prf: string }
  /// By a finger or face: the bytes the phone opened for it (base64).
  | { op: "unlock"; finger: string }
  /// Asks the system's key store again; answers as `init` does.
  | { op: "unlockAgain" }
  /// Goes on to the other ways while the system's key store hasn't answered;
  /// once it opens the device, the page starts again.
  | { op: "unlockOther" }
  /// Opens it with its account's name and password, by the secret the
  /// account's vault keeps for it.
  | { op: "unlockByAccount"; name: string; password: string }
  /// The person sets no new PIN or password after that.
  | { op: "unlockedAsIs" }
  /// The system's key store's answer to the worker's call `id` (`Push`).
  | { op: "systemAnswer"; id: number; answer: KeyStoreAnswer }
  /// How cleaning a file went (`CleanCall`).
  | { op: "cleanAnswer"; id: string; answer: CleanAnswer }
  | { op: "lockState" }
  /// Minutes without input after which a locked device locks again, or
  /// null for only when the app closes.
  | { op: "lockIdle"; idle: number | null }
  /// Sets how this device unlocks: each of the PIN or password and the
  /// passkey (its credential, the lock's salt and the PRF output for it,
  /// base64url) set anew, kept, or dropped (null); neither turns the lock
  /// off. `current` proves a way set now, when one is.
  | {
      op: "lockSet";
      current?: { pin: string } | { prf: string } | { finger: string };
      pin: { pin: string } | "keep" | null;
      passkey: LockPasskey | "keep" | null;
      /// Remote wipe on or off; left out, as it is.
      remote?: boolean;
    }
  /// Has a finger or face the phone knows open this device too, or no
  /// longer: 32 bytes it gives back only then, and what it made of them
  /// (base64).
  | { op: "lockFinger"; current: { pin: string }; finger: { opened: string; sealed: string } | null }
  /// How the system's key store and this device stand. The system may ask the
  /// person for a password first.
  | { op: "systemState" }
  /// Has the system's key store keep this device's key from its next start
  /// on: `password` is the account's, or `current` proves the device's own
  /// where the account has none.
  | { op: "systemUse"; password: string }
  | { op: "systemUse"; current: { pin: string } }
  /// Changes how a device whose key the system's key store keeps opens: its
  /// own PIN or password set anew, kept, or dropped (null), and whether it
  /// is asked for each time the app opens. `current` proves it where it is
  /// asked for now; `byAccount` stands for the account's password this run
  /// was opened with.
  | {
      op: "systemSet";
      current?: { pin: string } | { finger: string } | { byAccount: true };
      pin: { pin: string } | "keep" | null;
      asks: boolean;
      /// Remote wipe on or off; left out, as it is.
      remote?: boolean;
    }
  /// Puts the device's key back beside its data, or under its PIN or
  /// password alone where that is asked for each time.
  | { op: "systemStop"; current?: { pin: string } }
  /// Checks the proof a lock change will carry, before a passkey is made
  /// for it, so a wrong one leaves no passkey behind.
  | { op: "lockCheck"; current: { pin: string } | { prf: string } }
  /// Deletes everything this device keeps: its unlock was lost.
  | { op: "eraseDevice" }
  /// The same where the account here can't be read, at the person's word, and
  /// opens anew: answers as `init`. The app's copy of what was damaged stays.
  | { op: "eraseDamaged" }
  /// After "anew": gives all that isn't stored to a worker beside this one,
  /// which saves it for this one. False where nothing is open yet.
  | { op: "handOver"; to: MessagePort }
  | { op: "saveFor"; from: MessagePort }
  /// To the first: what it gave is stored, as the other answered.
  | { op: "savedBy"; marks: { epoch?: string; signIn?: string } }
  /// Calls: `where` as in CallEvent. `callRoom` gives LiveKit's
  /// participants (device keys), this device's own included; with `back`,
  /// after the call's connection was gone, it is done once the server
  /// answered. `callUnseen` says that it is gone, or seems to be, and is done
  /// once the server answers.
  | { op: "joinCall"; where: string; channel: number }
  | { op: "callRoom"; where: string; channel: number; devices: string[]; back: boolean }
  | { op: "callUnseen"; where: string; channel: number }
  /// Whether frames of `device` open, as callOpens.ts notices it.
  | { op: "callBlind"; where: string; channel: number; device: string; blind: boolean }
  | { op: "leaveCall"; where: string; channel: number }
  /// Leaves a line in a conversation for its call: that this account
  /// called and no one answered, or declined the call it was rung for.
  | { op: "callNote"; where: string; channel: number; note: CallNote }
  /// The names of the people at `where` (as in CallEvent), by hex identity.
  | { op: "callNames"; where: string }
  /// An invite's community; `host` names another server than this one.
  | { op: "preview"; inviteCode: string; host?: string }
  /// The user name that `typed`, what a person is called, gives them here.
  | { op: "userName"; typed: string }
  /// `name`, here and below: the user name the person chose; without it, the
  /// one their display name gives. Both ways answer the one they got.
  | { op: "passkeyStart"; displayName: string; name?: string; admission: Admission; communityName?: string }
  | { op: "passkeyFinish"; credential: unknown; prfOutput: string; credentialId: string }
  | { op: "passwordRegister"; displayName: string; name?: string; admission: Admission; communityName?: string; password: string }
  /// Sends in a community's channel, or in a conversation's. `community`,
  /// here and below: the host of the one the page showed, where another may
  /// have been opened since.
  /// `files`: uploads (ids `attach` answered) sent with the text, which
  /// may then be empty.
  /// `thread`: the root (as its message gave id and hash) of the thread
  /// the text replies in; `title`: a forum post's title. Neither in a
  /// conversation.
  | {
      op: "send";
      /// What the page calls it (`PendingMessage.key`).
      key: string;
      channel: number;
      text: string;
      community?: string;
      conversation?: string;
      files?: string[];
      thread?: ThreadRef;
      title?: string;
      replyTo?: { id: number; ref: string };
      emoji?: CustomEmoji[];
      previews?: LinkPreview[];
      /// The key of the draft it was written as, which ends with it.
      draft?: string;
      /// Set by the worker as it first goes: 16 random bytes (base64url)
      /// that make every try of it one message to its server.
      sendId?: string;
      /// Set with it: how long it was to stay then, in seconds.
      disappearsAfter?: number;
    }
  /// Sends a message that failed once more, or forgets it.
  | { op: "sendAgain" | "discard"; key: string; conversation?: string }
  /// Takes back a message that waits (`PendingMessage.waits`), to go on with
  /// it, its files without their hidden data where `clean`, as the field says:
  /// answers those that are still at hand (`TakenBack`), which are in the
  /// composer again.
  | { op: "takeBack"; key: string; clean: boolean; conversation?: string }
  /// Sends those of its files as they are whose hidden data can't be removed.
  | { op: "sendAsIs"; key: string; files: string[] }
  /// Fetches the newest replies of the thread `root` roots in `channel`.
  | { op: "openThread"; channel: number; root: number }
  /// That thread isn't shown any more.
  | { op: "closeThread"; community: string; channel: number; root: number }
  /// Replaces `channel`'s pinned messages (newest pin first); needs
  /// Manage Messages.
  | { op: "setPins"; channel: number; pins: ThreadRef[] }
  /// Adds this member's reaction `emoji` to message `target`, or takes it
  /// away (`remove`). `thread`, here and in `edit`: the thread `target` is
  /// in, whose pages then carry the reaction or edit.
  | {
      op: "react";
      channel: number;
      community?: string;
      conversation?: string;
      target: number;
      targetRef: string;
      emoji: string;
      custom?: CustomEmoji;
      remove: boolean;
      thread?: ThreadRef;
    }
  /// Replaces the text of this member's own message `target`.
  | {
      op: "edit";
      channel: number;
      community?: string;
      conversation?: string;
      target: number;
      targetRef: string;
      text: string;
      emoji?: CustomEmoji[];
      previews?: LinkPreview[];
      thread?: ThreadRef;
    }
  /// Forgets this member's edit of message `id` that wasn't taken
  /// (`ChatMessage.unsaved`).
  | { op: "dropEdit"; channel: number; community?: string; conversation?: string; id: number }
  /// Deletes this member's own message `id`, for everyone; or, `hide`, any
  /// message on this device only. `agreed`: the server may learn by it who
  /// wrote the message.
  | { op: "deleteMessage"; channel: number; community?: string; conversation?: string; id: number; hide?: boolean; agreed?: boolean }
  /// Whether deleting this member's own message `id` in the community shown
  /// tells the server who wrote it: boolean.
  | { op: "deletingTells"; channel: number; community: string; id: number }
  /// Sends `/name args` sealed to the bot `bot` (hex identity).
  | { op: "command"; channel: number; community: string; bot: string; name: string; args: string }
  /// A bot card's name and commands, from its code: BotCard.
  | { op: "botCard"; code: string }
  /// Seals and uploads `file` for the channel, without its hidden data unless
  /// `clean` is false; answers the upload's id at
  /// once, its progress showing in `uploads`.
  /// `batch`: those chosen at once, so that what is too large is named together.
  /// `size`: a picture's or video's, in pixels, where the page could tell.
  /// `root`: the thread it is for, by its first message.
  | { op: "attach"; id?: string; channel: number; root?: number; community?: string; conversation?: string; file: File; size?: { width: number; height: number }; clean?: boolean; batch?: string }
  /// Uploads the files `ids` in the composer again, with or without their
  /// hidden data.
  | { op: "cleanUploads"; ids: string[]; clean: boolean }
  /// Sends one file as it is, whatever is wanted for the others.
  | { op: "uploadAsIs"; id: string }
  /// Stores drafts as they now are, by key (drafts.ts); null erases one.
  | { op: "keepDrafts"; drafts: Record<string, Draft | null> }
  /// The emoji last used here, the newest first, to keep with the account.
  | { op: "keepEmoji"; used: string[] }
  /// Removes an upload from the composer.
  | { op: "unattach"; id: string }
  /// Fetches and opens a file a message carries: answers a Blob, typed
  /// only for the image types shown inline. `where` is the server's host,
  /// or the conversation's key.
  | { op: "openFile"; where: string; channel: number; message: number; index: number }
  /// Answers whether this device found nothing against it; the server may
  /// still refuse it.
  /// With `anew` a change that writes a name may have it read under a new
  /// key while others may hold the older one (`mayNameAnew`): only where the
  /// person said so (NamesAnew.tsx).
  | { op: "act"; action: Action & { anew?: true } }
  /// The person leaves what `leftOpen` or `stillThere` of the community on
  /// `host` names `id` as it is: this device shows it no more.
  | { op: "letBe"; host: string; id: string }
  /// The person takes away themselves what `leftOpen` names `id` ("taken"), or
  /// gives it back ("given").
  /// Answers as "act".
  | { op: "takeAgain"; host: string; id: string }
  /// The person goes on with the state of a server that went back to an older
  /// one (`wentOn`): `where` is a server or a conversation.
  | { op: "goOn"; where: string; id: string }
  /// The list of members said of `member` that their keys changed.
  | { op: "keysShown"; member: string }
  /// Sends what waits in a channel of the shown community, and what is
  /// written there from now on, though it was opened to those
  /// `entry` stands for (`Channel.opened`).
  | { op: "sendAnyway"; channel: number; entry: number }
  /// Sends in a channel though nobody in charge was seen since `since`
  /// (`Community.trust`), or has what is written there wait for them.
  | { op: "ownerAway"; conversation?: string; channel: number; since: number; send: boolean }
  /// `text`, the first of `changesLost` of the community shown or of
  /// conversation `key`, was read.
  | { op: "changeLostRead"; text: string; key?: string }
  /// Asks anew how the machine of the account's own server is doing
  /// (`HomeScreen.hostState`), or with `wish` has it back up now or install
  /// the next version tonight. Fails with why it won't.
  | { op: "hostState"; wish?: "backup" | "update" }
  /// Starts the names of the community shown, or of group `key`, anew
  /// (`nameAnewAt`).
  | { op: "nameAnew"; key?: string }
  /// Reports a message of the shown community to its moderators: answers
  /// how many moderators it reached.
  | { op: "report"; channel: number; id: number; reason: ReportReason; comment: string }
  | { op: "fetchReports" }
  | { op: "closeReport"; id: number }
  | { op: "createInvite"; hours: number; maxUses: number }
  /// Makes a channel nobody but this member, the owner and administrators
  /// ever saw (privateChannel.ts). Answers what is left to do by hand, or
  /// null.
  | { op: "createPrivateChannel"; channel: NewChannel }
  /// The shown community's invites, newest first: Invite[].
  | { op: "invites" }
  /// How many messages of `member` this account could delete, by age:
  /// RecentMessages.
  | { op: "recentOf"; member: string }
  /// Removes or bans someone, and what was picked of what they leave.
  /// Answers with a `Removed`; what isn't done after the removal itself is
  /// said on the screen too.
  | { op: "remove"; removal: Removal }
  /// Answers an `AuditPage`: the newest `limit` entries, of one kind and
  /// done by or to one person where those are given.
  | { op: "audit"; person?: string; kind?: AuditKind; limit: number }
  /// The person has saved `key`, the recovery key they were shown.
  | { op: "recoverySaved"; key: string }
  /// Answers the recovery key this device keeps, by the account's password or
  /// its passkey's output. Where it is here plain, this makes the copy that
  /// stays after it.
  | { op: "recoveryOpen"; by: { password: string } | { prfOutput: string; credentialId: string } }
  /// The notice that a move gave the account another name was read.
  | { op: "renamedRead" }
  /// The person made the change this device heard of: it follows the move,
  /// or deletes what it kept. It says what they were asked about.
  | { op: "followMove"; address: string | null; removed: boolean }
  /// They didn't: the account keeps what it had.
  | { op: "refuseMove" }
  /// Whether this device can tell its home of a move: false once its
  /// sign-in there has ended.
  | { op: "canTellHome" }
  /// Whether this device may move the account: false where its home knows
  /// another that was on the account before it.
  | { op: "mayMove" }
  /// Takes a server's door from a link; with `wait`, answers whether it lets
  /// this device in, whether the account is in a community there, and whether
  /// the server itself turned the link down.
  | { op: "door"; host: string; door: string; wait?: boolean }
  /// The link to `path` at `host`, with its door while it is private;
  /// `needsDoor` where it is and this device doesn't know it.
  | { op: "linkTo"; host: string; path: string }
  /// This private server's own link and its QR code, or null.
  | { op: "ownLink" }
  /// Takes the newest of the account's saved lists from its home, and answers
  /// the names of those a move would lose, as neither has them; null for none.
  | { op: "moveLoses" }
  /// Replaces the account's recovery key with a new one, shown for saving
  /// once its home holds it. `recovery` is the current one; empty uses the
  /// one this device made and still shows.
  | { op: "changeRecovery"; recovery: string }
  /// Brings `vaultLocked` and `stuckIn` up to date with the home.
  | { op: "refreshRecovery" }
  /// Opens what the home keeps for the account with the recovery key, and
  /// brings `stuckIn` up to date. Answers as `askCompared` does.
  /// `compared`, here and with a password or keys changed by the recovery
  /// key: the person compared safety numbers, where `askCompared` said to ask.
  | { op: "checkRecovery"; recovery: string; compared?: boolean }
  /// Whether nothing shows that this is the account that `recovery`, the
  /// account's recovery key as far as it is typed, was made for: boolean.
  | { op: "askCompared"; recovery: string }
  /// Offers the community shown, its owner's, to `member`. `recovery` is the
  /// account's recovery key, which signs the offer; empty uses the one this
  /// device still holds.
  | { op: "offerCommunity"; member: string; recovery: string }
  /// Whether this server takes accounts without an invite.
  | { op: "signupOpen" }
  /// Whether the setup link with `token` may still set this server up.
  | { op: "setupLinkWorks"; token: string }
  /// Saves this account's profile (shared, sealed, with whoever reads its
  /// messages) and its display name (in its public identity document).
  | {
      op: "saveProfile";
      displayName: string;
      status: string;
      about: string;
      picture: Uint8Array | null;
      pictureType: string | null;
    }
  /// The test call is done with on the server shown.
  | { op: "callChecked" }
  /// What someone with `role` and no other may do in each channel: `RoleSees`.
  | { op: "viewAs"; role: number }
  /** Signs this browser in to an existing account by passkey (the page
   * runs the passkey prompt between start and finish) or by password. */
  | { op: "signInPasskeyStart" }
  | {
      op: "signInPasskeyFinish";
      credential: unknown;
      prfOutput: string | null;
      credentialId: string;
      inviteCode?: string;
    }
  | { op: "signInPassword"; name: string; password: string; inviteCode?: string }
  /// Signs in with the recovery key, as typed, and sets `password`.
  /// `anyway`: the warning they go on from, that nothing shows it to be the
  /// key's account (`UNCONFIRMED`).
  | { op: "signInRecovery"; name: string; recovery: string; password: string; inviteCode?: string; anyway?: string }
  /// Makes this device's account again, with the same keys, at a home that
  /// went back to before it was made. Answers its new address where its
  /// name was taken.
  | { op: "signUpAgain"; password: string }
  /// The name of the account this home has under what was typed, or null for
  /// none, asked before a locked device, which can't say whose it is, is
  /// erased.
  | { op: "hasAccount"; name: string }
  /// Moving home. The two pages' workers talk over a message channel whose
  /// ends the pages pass on, so the identity never reaches either page.
  /// On the page of the account's current home: hands the identity over on
  /// `port`; the move's document reaches this device through the new
  /// home's community log.
  | { op: "moveHandover"; port: MessagePort }
  | { op: "moveTold" }
  /// On the new home's page: takes what comes on `port`, sent by a page of
  /// the origin `from`, and says which account it is.
  | { op: "moveTake"; port: MessagePort; from: string }
  /// The tries to make a moving account here that got no clear answer
  /// (`MoveTry[]`, moveTries.ts): those of the account handed over, or before
  /// that everybody's. And an end to telling of any. `has`: the
  /// server just said that the account is here, asked for one of that name.
  | { op: "moveTries"; has?: string }
  | { op: "forgetMoveTries" }
  /** Links this browser from a signed-in device: `linkStart` answers the
   * link and its QR code (SVG), `linkCode` the code to type there once
   * that device opened the link, `linkFinish` the address of the account
   * it sent. `linkUse` signs in to that account once the person confirmed
   * it by its `address`, `linkDecline` refuses it, and `linkKept` answers the address of
   * one still kept (a sign-in whose answer was lost), or null. */
  | { op: "linkStart" }
  | { op: "linkCode" }
  | { op: "linkFinish" }
  | { op: "linkKept" }
  | { op: "linkUse"; address: string; inviteCode?: string }
  | { op: "linkDecline" }
  | { op: "linkCancel" }
  /** A sign-in that failed with `LISTS_OLDER`, as the server left out some
   * of the account's lists: `signInGoOn` reads them again and goes on,
   * with `anyway` whatever is missing; `signInStop` gives it up. */
  | { op: "signInGoOn"; anyway: boolean }
  | { op: "signInStop" }
  /** On a signed-in device: opens a new device's link (answers the
   * address it will sign in as), then sends the account once the code
   * typed matches. */
  | { op: "linkAccept"; link: string }
  | { op: "linkConfirm"; code: string }
  /// Joins the community on `host` with an invite; settles once a member.
  | { op: "join"; host: string; inviteCode: string }
  /// Gives up a join still under way of a community this account was out
  /// of; what was kept of it comes back. Any other join goes on.
  | { op: "cancelJoin"; host: string; inviteCode: string }
  /// Shows another server's community.
  | { op: "switch"; host: string }
  /// Leaves the community shown; another server's is then forgotten.
  | { op: "leave" }
  /// Drops a server this account was removed from, from every device.
  | { op: "forget"; host: string }
  /// Shows Home: friends, requests and conversations; `conversation` opens
  /// one there.
  | { op: "home"; conversation?: string | null }
  /// What the page shows: the channel of the server shown (`place` its
  /// host) or the conversation shown (`place` its key), and whether the
  /// page is seen. Messages shown while it is seen are read.
  | { op: "viewing"; place: string | null; channel: number | null; visible: boolean }
  /// The account's warning came on screen.
  | { op: "warningSeen"; warning: string }
  /// The person read when the lists this device signed in with changed.
  | { op: "listsFromSeen" }
  /// The person has read that this device's lock didn't come along.
  | { op: "lockLeftSeen" }
  /// The person has read the warning that `warningEnds` says ends so.
  | { op: "warningDone" }
  /// Makes the kept messages anew where they are damaged (`repairable`), with
  /// what can still be read. Answers how many that is, null where nothing was
  /// damaged after all. The page is to be reloaded then.
  | { op: "repairMessages" }
  /// Has what this device holds of the vault's `items`, which `lacking`
  /// named, count as the newest.
  | { op: "useListsHere"; items: string[] }
  /// Changes this device's notification settings.
  | { op: "notify"; on?: boolean; text?: boolean }
  /// Makes or takes back choices of "Make this stricter", on all the
  /// account's devices.
  | { op: "strict"; choices: StrictChoice[]; on: boolean }
  /// Sets what `place` (levels.ts) notifies of, on all the account's
  /// devices: what is given changes. `until` as `PlaceEntry.until`.
  /// Getting an account back through friends (helpers.ts).
  | { op: "helpers"; ask: HelpersRequest }
  /// Chooses this account's state on all its devices, until then (Unix ms;
  /// null: until changed).
  | { op: "status"; choice: Choice; until: number | null }
  /// Its status message, likewise; without emoji and text it has none.
  | { op: "statusLine"; emoji: string; text: string; until: number | null }
  /// Shows the status in `place`, or no longer, though someone blocked is
  /// there.
  | { op: "statusAnyway"; place: string; on: boolean }
  /// Whether this device is unused (activity.ts).
  | { op: "idle"; idle: boolean }
  | { op: "place"; place: string; level?: WakeLevel | null; until?: number | null }
  /// The home's key for push subscriptions, base64url; null where it
  /// couldn't give it just now.
  | { op: "pushKey" }
  /// The browser's push subscription, made with `pushKey`, or why there
  /// is none. `by`: what the push service is called. Answers a PushTaken.
  | { op: "pushSubscription"; subscription: { endpoint: string; p256dh: string; auth: string } | null; problem?: string; by?: string }
  /// Sends a friend request to an address such as `bo@chat.example`, only
  /// if it is that of `identity` (hex) where that is given.
  /// By an address or a friend link. Refused with the code `KEYS_DIFFER`,
  /// unless `anyway`, where the answer names another key than is known here.
  /// `identity`, hex: only if the answer names this one.
  | { op: "addFriend"; address: string; identity?: string; anyway?: boolean }
  /// This account's own friend link, to send somebody: a string.
  | { op: "friendLink" }
  /// Of the open doubt about `address`: the safety numbers of its two keys
  /// (`{held, seen}` or null), which of them its home gives now ("held",
  /// "seen", "other" or "away"), and that the person is done with it.
  /// `held` and `seen` are the keys the page shows it with: refused where the
  /// doubt is about others by now.
  | { op: "keyDoubtNumbers" | "keyDoubtHome" | "keyDoubtDone"; address: string; held: string; seen: string }
  /// Accepts or declines a friend request waiting in the inbox.
  /// Refused as `addFriend` is, and where the request isn't by `identity`
  /// (hex).
  | { op: "answerRequest"; id: number; identity: string; accept: boolean; anyway?: boolean }
  | { op: "removeFriend"; identity: string }
  /// Withdraws a friend request not yet answered.
  | { op: "cancelRequest"; identity: string }
  /// Starts a group conversation with up to 9 friends.
  | { op: "startGroup"; identities: string[]; name: string }
  /// Changes group `key`'s name, for everyone in it.
  | { op: "renameGroup"; key: string; name: string }
  /// Sets how long messages sent from now on stay in conversation `key`,
  /// in seconds; 0: for good.
  | { op: "setMessageTimer"; key: string; seconds: number }
  /// Who last changed that (`TimerSet`), or null.
  | { op: "timerSet"; key: string }
  /// Invites friends to group `key`: each joins once their app opens.
  | { op: "addToGroup"; key: string; identities: string[] }
  /// Takes `member` (hex), in group `key` or invited to it, out of it and
  /// keeps them out, which its owner may do.
  | { op: "removeFromGroup"; key: string; member: string }
  /// Leaves group `key`, and takes it off this account's list.
  | { op: "leaveGroup"; key: string }
  /// Starts a group again with the same friends, on this account's home,
  /// in place of `key`, whose server is gone.
  | { op: "restartGroup"; key: string }
  /// Takes `key` off the list, deleting what each device kept of it: a
  /// conversation that was replaced, or a group whose server is gone or
  /// that this account is no longer in or hasn't got into.
  | { op: "removeConversation"; key: string }
  /// Moves conversation `key` to `to`, a server one of its members calls
  /// home: copied there, then followed by every member's app.
  | { op: "moveConversation"; key: string; to: string }
  /// Turns the copies of conversation `key` that its members' home servers
  /// keep on or off, for every member.
  | { op: "setReplicas"; key: string; on: boolean }
  /// Turns copies of conversation `key` on the servers of its server's
  /// network on (naming each of them in its log) or off (naming none).
  | { op: "setNetworkCopies"; key: string; on: boolean }
  /// Turns copies of the community shown on the servers of its server's
  /// network that keep copies of communities on (naming each in its log)
  /// or off (naming none).
  | { op: "setCommunityCopies"; on: boolean }
  /// Moves the community shown to `to`, a server keeping its copy.
  | { op: "moveCommunity"; to: string }
  /// Answers with a `CopyState` by server, for each its log names.
  | { op: "copyStates" }
  /// Revokes each live invite link of the community shown that is for
  /// anyone and reveals its code when used: none may stand while servers
  /// keep copies of it.
  | { op: "revokeRevealingInvites" }
  /// Adds messages this device kept of `channel` to those shown, older or
  /// newer than the ones drawn, which `around` names by id.
  /// This and those below go by the open `thread`, by its root's id, where
  /// they name one.
  | { op: "earlier" | "later"; channel: number; thread?: number; conversation?: string; around: { from: number; to: number } }
  /// Shows the kept messages of `channel` around the one `rank` places after
  /// the oldest: answers its id, or null.
  | { op: "showAt"; channel: number; thread?: number; rank: number; conversation?: string }
  /// The newest message read of `channel` before it was opened, by id; null
  /// where nothing tells.
  | { op: "lastRead"; channel: number; conversation?: string }
  /// Shows only the newest messages of `channel` again.
  | { op: "latest"; channel: number; thread?: number; conversation?: string }
  /// The thread of `channel` that message `id` is in, or, being a forum's
  /// post, begins: answers its root's id, null for a message in none or one
  /// that isn't here.
  | { op: "threadOf"; channel: number; id: number }
  /// Searches the messages this device kept of the community shown, of a
  /// conversation, or of all of them (`everywhere`): answers a
  /// `SearchReply`, or null where this device keeps no messages.
  | { op: "search"; query: string; conversation?: string; everywhere: boolean; limit: number }
  /// Shows the kept messages of `channel` around message `id`: answers
  /// whether it is now shown.
  | { op: "showFrom"; channel: number; thread?: number; id: number; conversation?: string }
  | { op: "settings"; dmsAtHome: boolean }
  /** Contact verification; `identity` is the other person's hex identity
   * key. `contactCheck` answers `{ number, qr }`: the safety number both
   * see and the SVG of this side's QR code. `checkContactCode` checks text
   * scanned from their QR code and answers "matches" (and marks them
   * verified), "differs" or "unreadable". `keyChangeSeen` acknowledges
   * the notice that their key changed. */
  | { op: "contactCheck"; identity: string }
  | { op: "checkContactCode"; identity: string; code: string }
  | { op: "setVerified"; identity: string; verified: boolean }
  | { op: "keyChangeSeen"; identity: string }
  /// Blocks someone, or takes it back, on every device of the account;
  /// `identity` is a hex key they are known by. They aren't told.
  | { op: "block"; identity: string; name: string; address?: string }
  | { op: "unblock"; identity: string }
  /// With `recovery`, the recovery key as typed, it also deletes what it
  /// kept where it was on the account before this one.
  | { op: "removeDevice"; device: string; recovery?: string }
  /// Whether removing that device also has it delete what it kept, or only
  /// signs it out, as one that was on the account before this one.
  | { op: "removalErases"; device: string }
  /// Takes this device off the account and deletes all it kept; `anyway`:
  /// even where the home can't be told, which then still lists it.
  | { op: "signOutHere"; anyway: boolean }
  /// Whether the account this device keeps is from before the server was set
  /// up anew, asked before a setup link (`claim`: its token) or an invite
  /// link opens. Resolves once the server has said, or can't be asked.
  | { op: "fromBefore"; claim: string | null }
  /// Puts password `next` in place of `current`.
  /// `recovery`: the recovery key as typed, in place of `current`. Answers
  /// the recovery key where nobody saved it and this device couldn't keep a
  /// copy for `next`: string | null.
  /// `passkey`: one just used, as `passkeyAsk` asked, in place of either.
  | {
      op: "changePassword";
      current: string;
      next: string;
      recovery?: string;
      compared?: boolean;
      passkey?: { ceremony: string; credential: unknown; prfOutput: string | null; credentialId: string };
    }
  /// Joins the community shown again, as `Screen.joinsAgain` says.
  | { op: "joinAgain" }
  /// This device's answer to password changes and sign-ins: they were the
  /// person's own.
  | { op: "noticesSeen"; ids: number[] }
  /// The sign-ins these notices tell of weren't the person's: signs each out,
  /// and takes the device it added off the account; answers false where nothing of
  /// it was left. The notices stay.
  | { op: "notMine"; ids: number[] }
  /// Asks for the password `next` without the old one, which counts three
  /// days later unless somebody objects; answers when. `current` proves this
  /// device's lock, where it has one.
  | { op: "askPassword"; next: string; current?: { pin: string } | { prf: string } }
  /// Drops the password that waits.
  | { op: "cancelPassword" }
  /// The options for a passkey of the account, and their ceremony, for a
  /// `WayIn`.
  | { op: "passkeyAsk" }
  /// Has this home let the account move to `host`; false where it can't be
  /// reached.
  | { op: "moveAllow"; host: string; way: WayIn }
  /// The account's passkeys: OwnPasskeys.
  | { op: "passkeys" }
  | { op: "addPasskeyStart" }
  | { op: "addPasskeyFinish"; adding: string; passkey: { credential: unknown; prfOutput: string; credentialId: string }; way: WayIn }
  | { op: "removePasskey"; id: string; way: WayIn }
  /// In a browser signed in to nothing: takes an app's link, then signs that
  /// app in with a passkey used here, once the code typed matches.
  | { op: "linkOpen"; link: string }
  | { op: "linkByPasskey"; code: string; ceremony: string; passkey: { credential: unknown; prfOutput: string | null; credentialId: string } }
  /// The person read that the last copy of the recovery key ended.
  | { op: "copyEndSeen" }
  /// Leaves what it can reach, then deletes the account by the recovery key,
  /// as typed (`Deleted`).
  | { op: "deleteAccount"; recovery: string; confirmed: string[] }
  /// Answers where the account is signed in (`SignedIn[]`), or null where
  /// this device isn't signed in to it, or it moved.
  | { op: "signIns" }
  /// Ends one that `signIns` answered.
  | { op: "endSignIn"; id: number }
  /// A device already off the account is to delete what it kept.
  | { op: "eraseOther"; device: string; recovery?: string }
  /// The person changed the keys this device heard were changed: it deletes
  /// what it kept.
  | { op: "followKeys" }
  /// What a key change must make: a new password when the account has one.
  /// `keyHere`: this device can show the recovery key it takes.
  | { op: "keyChangeNeeds" }
  /// How many messages written on this device weren't sent, or not yet.
  | { op: "unsentCount" }
  /// Starts a key change: checks the recovery key and asks the home for
  /// the new credentials' ceremonies; answers the passkey's creation
  /// options, or null when no passkey is made.
  | { op: "changeKeysStart"; recovery: string; compared?: boolean; passkey: boolean; password: string | null; anyway?: boolean }
  /// Answers the recovery key where nobody saved it and this device couldn't
  /// keep a copy for the new sign-in: string | null.
  | {
      op: "changeKeysFinish";
      passkey: { credential: unknown; prfOutput: string; credentialId: string } | null;
    };

/// A change to the community the member asks for; members are hex
/// identity keys and permissions bit sets.
export type Action =
  | { kind: "createCategory"; name: string }
  | { kind: "createChannel"; name: string; voice?: boolean; forum?: boolean; category?: number; slowmode?: number }
  | {
      kind: "editChannel";
      channel: number;
      name?: string;
      topic?: string;
      category?: number;
      position?: number;
      synced?: boolean;
      slowmode?: number;
    }
  | { kind: "editCategory"; category: number; name?: string; position?: number }
  /// `ref`: the message's own, so that no other is deleted that has its
  /// number since.
  | { kind: "deleteMessage"; channel: number; id: number; ref?: string }
  | { kind: "deleteChannel"; channel: number }
  | { kind: "deleteCategory"; category: number }
  | { kind: "createRole"; name: string; color?: number; permissions?: number }
  | {
      kind: "editRole";
      role: number;
      name?: string;
      color?: number;
      permissions?: number;
      hoist?: boolean;
      mentionable?: boolean;
    }
  | { kind: "deleteRole"; role: number }
  | { kind: "moveRole"; role: number; position: number }
  | { kind: "setMemberRoles"; member: string; roles: number[] }
  /// Of a channel, or of a category for the channels that follow it.
  | ({ kind: "setOverwrite" } & ({ channel: number } | { category: number }) & { role?: number; member?: string; allow: number; deny: number })
  | { kind: "kick"; member: string; reason?: string }
  | { kind: "ban"; member: string; reason?: string }
  | { kind: "unban"; member: string }
  | { kind: "timeout"; member: string; until: number; reason?: string }
  /// `invite`: its id.
  | { kind: "revokeInvite"; invite: string }
  /// Nobody may join without an invite any more.
  | { kind: "closeJoining" }
  | { kind: "setNickname"; member: string; nickname: string }
  | { kind: "rename"; name: string }
  | { kind: "setVerification"; level: Verification }
  | { kind: "setMessageTimer"; seconds: number }
  | { kind: "setAutomod"; rules: AutomodRule[] }
  /// Lets a member held back by the approval level take part.
  | { kind: "approve"; member: string }
  /// The owner takes back the offer to hand the community over that
  /// `offerCommunity` made.
  | { kind: "withdrawOffer" }
  /// Accepts it, from `member`, the owner.
  | { kind: "takeOver"; member: string }
  | { kind: "addBot"; card: string; channels: ChannelGrant[] }
  | { kind: "editBot"; member: string; channels: ChannelGrant[] }
  | { kind: "removeBot"; member: string }
  /// `token`: 32 random bytes, base64url, the secret in the webhook's URL.
  | { kind: "createWebhook"; channel: number; name: string; token: string; relayBot?: string }
  | { kind: "rotateWebhook"; webhook: number; token: string }
  | { kind: "deleteWebhook"; webhook: number };

/// What new members must pass before they may send or speak: nothing, a
/// 10-minute wait from joining, or a moderator's approval.
export type Verification = "none" | "wait" | "approval";

/// An automod rule: texts it matches are refused on members' devices and
/// hidden where they arrive anyway. Members holding Manage Messages in a
/// channel, and the exempt roles and channels, are not held to it.
export interface AutomodRule {
  name: string;
  /// Words and phrases; `*` at a term's start or end matches any letters
  /// there. `allow` lists words that never match.
  keywords?: { terms: string[]; allow: string[] };
  /// Any link, except to these domains and their subdomains.
  links?: { allowedDomains: string[] };
  exemptRoles: number[];
  exemptChannels: number[];
}

/// An invite, as the log has it.
export interface Invite {
  id: string;
  /// Hex; `makerName` as they are called, with the word where that isn't
  /// certain, once known.
  maker: string;
  makerName: string | null;
  /// Unix seconds.
  made: number | null;
  /// 0: never.
  expiresAt: number;
  /// 0: any number.
  maxUses: number;
  /// Whether someone can join by it, or why not: "banned" is its maker.
  state: "open" | "cancelled" | "banned" | "used" | "expired";
  /// Made by an older version: who joined by it left its code in the log,
  /// for every member to read.
  revealing: boolean;
  /// The only person it is for, hex.
  invitee: string | null;
  /// Who came by it, oldest first.
  joined: { member: string; name: string | null; at: number }[];
  /// The link itself, where this device made it: no other holds it.
  link: string | null;
}

/// Messages of someone this account could delete, by age.
export interface RecentMessages {
  hour: number;
  day: number;
  week: number;
}

/// What removing someone does.
export interface Removal {
  member: string;
  /// Else they may come back by another invite.
  ban: boolean;
  reason?: string;
  /// Cancels the invite links they made.
  invites: boolean;
  /// Cancels the links they came in by.
  cameBy: boolean;
  /// Deletes the webhooks whose URL they made.
  webhooks: boolean;
  /// Deletes what they sent since then, Unix seconds.
  since: number | null;
}

/// What came of a `Removal` once they were out.
export interface Removed {
  /// Messages known to be deleted.
  deleted: number;
  /// What isn't done, or not known to be, and why; null once all is.
  problem: string | null;
}

/// Why a message is reported.
export type ReportReason = "spam" | "harassment" | "harmful" | "other";

/// A report as a moderator sees it, opened and checked on this device.
export interface Report {
  id: number;
  channel: number;
  message: number;
  /// When it was filed, Unix seconds.
  createdAt: number;
  reason: ReportReason;
  comment: string;
  /// The reported message as its author signed it; null where it didn't
  /// check out (`problem` says why).
  sender: string | null;
  sentAt: number | null;
  /// A forum post's title; empty for none.
  title: string | null;
  text: string | null;
  /// For a reported edit: the message it claims to change, by id and
  /// `ref`.
  edits: { id: number; ref: string } | null;
  problem: string | null;
  /// When it was closed, Unix seconds, and by whom; null while open.
  closedAt: number | null;
  closedBy: string | null;
  /// As the log names them, also once they left.
  senderName: string | null;
  closedByName: string | null;
}

export interface ChannelGrant {
  channel: number;
  permissions: number;
}

export interface BotCommand {
  name: string;
  description: string;
}

/// A bot card read from its code, before the bot is added.
export interface BotCard {
  id: string;
  name: string;
  commands: BotCommand[];
}

export interface LeftOpen {
  /// For `letBe` and `takeAgain`.
  id: string;
  /// "webhook": a deleted one is there again; "webhookAddress": its old
  /// address works again; "joining": anybody may join; "taken": a member's
  /// place or a right, taken away where that doesn't count at the server that
  /// took over: whoever did it had lost the right to, say; "given": the other
  /// way, somebody is out or without a role that they had been given back before
  /// an earlier server failed. `text` says why.
  kind: "invite" | "webhook" | "webhookAddress" | "joining" | "taken" | "given";
  invite: string | null;
  webhook: number | null;
  /// Who had closed it or taken it away, hex.
  by: string;
  /// The whole in words, ready to show.
  text: string;
  /// What `takeAgain` takes; null unless "taken".
  takes: Takes | null;
  /// What `takeAgain` gives back, for "given" alone: "ban" lifts it, "roles" gives
  /// them. For "member" it does nothing: only an invite brings them back.
  gives?: Takes;
  /// Why that doesn't count at the server that took over: who did it had lost
  /// the right to, or the member was let in again since.
  why: "noRight" | "letInAgain" | null;
}

export interface Takes {
  /// "roles": those of `member`; "role": all of it; "permissions": of the role;
  /// "overwrite": of the member or role in `place`.
  what: "member" | "ban" | "timeout" | "roles" | "role" | "permissions" | "overwrite";
  member: { id: string; name: string } | null;
  roles: { id: number; name: string }[];
  place: { id: number; name: string; category: boolean } | null;
  /// The bits of those lost, for "permissions" and "overwrite".
  permissions: number;
  /// When a time-out ends (Unix seconds).
  until: number;
}

export interface StillThere {
  /// For `letBe`.
  id: string;
  channel: number;
  /// Its number at this server, decimal, and its `ref`; either may be unknown.
  message: string | null;
  ref: string | null;
  /// Who had deleted it, hex, where known.
  by: string | null;
}

export interface Webhook {
  /// Its entry's sequence, in its URL.
  id: number;
  channel: number;
  name: string;
  /// The bot that encrypts its posts (hex), or null: members' apps do.
  relayBot: string | null;
  /// SHA-256 of its URL's token, base64url.
  tokenHash: string;
  /// Who made its present URL, hex: they know it.
  maker: string;
}

export type Reply =
  | { ok: true; value?: unknown }
  | { ok: false; message: string; code?: string; identity?: string };

export interface Channel {
  id: number;
  name: string;
  topic: string;
  kind: "text" | "voice";
  /// A text channel whose top-level messages are titled posts, each read
  /// with its thread.
  forum: boolean;
  category: number | null;
  position: number;
  canView: boolean;
  canSend: boolean;
  /// May mention @everyone, @here and every role here.
  canMentionEveryone: boolean;
  canAttach: boolean;
  canManageMessages: boolean;
  canConnect: boolean;
  canSpeak: boolean;
  canVideo: boolean;
  canShareScreen: boolean;
  /// Seconds each member must wait between texts here (0: off).
  slowmode: number;
  /// Whether slow mode never holds this member back here.
  slowmodeExempt: boolean;
  /// Seconds this member must still wait to send here.
  slowWait: number;
  /// Who the server says is in the channel's call.
  voice: { identity: string; device: string }[];
  /// When (Unix ms) its call was seen to begin, for a call that began
  /// while this device was connected; null otherwise.
  callStarted: number | null;
  /// Who opened it to others against the rules (hex), a member or not any
  /// longer: what is written there waits (Opened.tsx). `entry` stands for
  /// whom it is open to, and is another once that is anyone else. `seen` has
  /// some of those who see it and shouldn't, of `count`, and `everyone` says
  /// that whoever joins will. `joined`: they all joined against
  /// the rules, so only removing them helps: by an invite of `by`, who is
  /// `banned` or was `timedOut` as they made it, or, `themselves`, `by` came
  /// back before their own time-out ended.
  opened?: { by: string; entry: number; seen: string[]; count: number; everyone: boolean; joined?: "banned" | "timedOut" | "themselves" | null } | null;
  /// What is written there waits, as nobody in charge was seen for a week
  /// (`Community.trust`, OwnerAway.tsx): for the person's answer, or, once
  /// they chose so (`waits`), for one of those. `holds`: something waits now.
  ownerAway?: { waits: boolean; holds: boolean } | null;
  /// Something written there has waited for a while for the server to say who
  /// in charge was seen, and may never go: it can be removed.
  awaitsServer?: boolean;
  /// The overwrites that apply here: the category's while synced.
  overwrites: Overwrite[];
  synced: boolean;
  /// Members who may view the channel; null: every member.
  viewers: string[] | null;
}

export interface Overwrite {
  role?: number;
  member?: string;
  allow: number;
  deny: number;
}

export interface Role {
  id: number;
  name: string;
  color: number;
  permissions: number;
  everyone: boolean;
  /// Its members are listed under it.
  hoist: boolean;
  /// Any member may mention it.
  mentionable: boolean;
}

/// What an entry of the audit log did, in the order it reads.
export type AuditPart =
  | string
  | { name: string }
  | { member: string; name: string | null }
  | { permissions: number }
  | { until: number }
  | { seconds: number };

export type AuditKind = "people" | "channels" | "roles" | "messages" | "community" | "devices";

export interface AuditLine {
  sequence: number;
  author: string;
  authorName: string | null;
  /// Unix seconds.
  time: number;
  kind: AuditKind;
  parts: AuditPart[];
  /// Whom it removed without banning them: the key they have now.
  removed: { id: string; name: string | null } | null;
  reason: string | null;
}

export interface AuditPage {
  entries: AuditLine[];
  more: boolean;
}

/// Who last changed how long messages stay, and when (Unix seconds).
export interface TimerSet {
  name: string;
  mine: boolean;
  time: number;
}

/// What the app itself looks up in the log.
export interface AuditEntry {
  sequence: number;
  author: string;
  time: number;
  kind: string;
  target?: string;
}

export interface Category {
  id: number;
  name: string;
  position: number;
  overwrites: Overwrite[];
}

/// An identity as a member's text names it.
export interface DoubtedKey {
  key: string;
  recovery: string;
  address: string;
}

export interface Member {
  /// The key the member takes part under, hex: a member key or the identity.
  id: string;
  /// The keys they had before it, hex: what they sent then keeps those.
  earlier?: string[];
  /// The identity behind it, hex: `id` itself unless `memberKey`, where it
  /// is the identity the member's profile names, once one was received.
  identity: string;
  /// The other identities seen behind `earlier` and `id`, hex: they changed
  /// their keys.
  was?: string[];
  /// Takes part under a member key (decision record 0006).
  memberKey: boolean;
  /// The name and address of `identity`.
  name: string;
  address: string;
  nickname: string;
  /// Their profile hasn't come, so `name` says only "someone unnamed": the first
  /// characters of their key (unnamed.tsx).
  unnamed?: string | null;
  /// Why it isn't certain who writes as them. `unread`: their log moved them to
  /// a new key and nothing read since says who has it, so `name` is that of the
  /// key before, and `identity` is `id`. `doubted`: something under their key
  /// was signed by somebody else, who may be using it; `identity` is who they
  /// are where that is certain all the same, and `id` otherwise.
  /// `checking`: the same, while their home is asked whether they changed their
  /// keys, for a few seconds at most.
  keysChanged?: "unread" | "doubted" | "checking" | "unconfirmed" | null;
  /// Who counts under their key and the others that were named under it, whom
  /// signed changes of keys may show to be one person (base64url). `fresh`: the
  /// doubt arose since the app started. Nothing the page shows.
  doubt?: { held: DoubtedKey; seen: DoubtedKey[]; fresh: boolean } | null;
  /// `unread` was said beside their name in an earlier run of the app: only
  /// their card says it now.
  keysTold?: boolean;
  /// Another member's name looks like this one's, so both show their address.
  alike?: boolean;
  owner: boolean;
  roles: number[];
  timeoutUntil: number;
  online: boolean;
  /// What they say of themselves, where they do.
  status?: MemberStatus;
  /// When they joined, Unix seconds, by their join.
  joinedAt: number;
  /// Held back by the verification level: they may read but not send.
  unverified: boolean;
  /// No longer here, and known only by name and address, to name what they
  /// wrote.
  former?: boolean;
  /// Set for a bot: its commands, and what it may do in each channel.
  /// `reads`: the channels it may view.
  bot: { commands: BotCommand[]; grants: ChannelGrant[]; reads: number[] } | null;
}

/// What is known of someone who left a community.
export type Former = Pick<Member, "identity" | "address" | "name" | "nickname" | "keysChanged">;

/// A conversation's text channel, as far as this account reads it: one
/// taken out of it may view no channel, but reads what its devices kept.
export function conversationChannel(view: View | null): Channel | null {
  return view?.community?.channels.find((c) => c.kind === "text" && (c.canView || view.removed)) ?? null;
}

export type RoleSees = { channel: number; permissions: number }[];

/// Something taken away or decided that a server put back to an older state
/// went on without, or that somebody did there who may not.
export interface MissingChange {
  text: string;
  /// Unix seconds; 0: not known.
  at: number;
  /// Somebody, or a device, is in there because of it and reads along.
  isIn: boolean;
  /// It was done there, and by what this device knows it doesn't count.
  undue: boolean;
  /// Who does it again, or undoes it where it is `undue`, once this person
  /// goes on: this app, that of `who`, the person by hand, or some of `who` if
  /// asked.
  again: "here" | "theirs" | "you" | "ask" | "nobody";
  who: string[];
}

export interface View {
  me: string;
  member: boolean;
  /// Was a member and was removed (or left).
  removed: boolean;
  /// Read from a replica, read-only, while its hub can't be reached.
  reading: boolean;
  /// Whether the server deletes messages that disappear.
  hubClears: boolean;
  /// The largest file it takes, in bytes; none where it hasn't said.
  maxFile?: number;
  /// How far its clock is ahead of this device's, in seconds; null while
  /// that isn't known.
  serverAhead: number | null;
  /// A time two other members have reached, by what they signed (Unix
  /// seconds): the server's clock can't be before it.
  newestSent: number;
  /// Ways in that another member had closed just before the server failed,
  /// which stand open at the one that took over; for those who may close them.
  leftOpen?: LeftOpen[];
  /// Messages another moderator had deleted just before the server failed,
  /// which the one that took over still has; for those who may delete them.
  stillThere?: StillThere[];
  /// The server was put back to an older state and went on from there, and the
  /// person hasn't said whether to follow it: what somebody had taken away or
  /// decided and counts there no more, how many other changes it lacks (`also`
  /// says what some of them did), and whether its log could be read, or that
  /// is still under way. `id` changes with what it says.
  wentOn?: { id: string; missing: MissingChange[]; others: number; also: string[]; othersDone: number; looking: boolean; readable: boolean } | null;
  /// It went back to before this member joined, and doesn't know them yet.
  joinLost?: boolean;
  /// It knows them by the keys they had before: this app says it again.
  keysLost?: boolean;
  /// Other keys have the place of theirs there.
  keysReplaced?: boolean;
  community: {
    name: string;
    /// The founding entry's hash, base64url: invite links carry it.
    root: string;
    /// The key its names are sealed with, base64url, which invite links
    /// carry after the `#`; null while this device lacks it.
    namesKey: string | null;
    /// Nobody can open the names that can't be read here any more, and this
    /// member may give new ones.
    namesLost?: boolean;
    /// This device can open none of the names, others may, and this member
    /// may write them anew by saying so.
    mayNameAnew?: boolean;
    /// From when on (Unix ms) this member may start the names anew though
    /// they manage nothing here, as nobody who can read them came; null: not
    /// at all.
    nameAnewAt?: number | null;
    /// Who last did, or named everything anew, and when (Unix seconds).
    namedAnew?: { by: string; at: number } | null;
    /// Somebody else may be using this account's own member key here.
    keyTaken?: boolean;
    /// Whether the owner or two others in charge were seen lately ("warn":
    /// not for a day, "paused": for a week), and when that was (Unix
    /// seconds). `moderators`: how many could stand in for the owner, two of
    /// them together. `strict`: the person chose never to send meanwhile.
    /// Null while it isn't known.
    trust?: { level: "fine" | "warn" | "paused"; since: number; moderators: number; strict: boolean } | null;
    channels: Channel[];
    categories: Category[];
    members: Member[];
    /// Highest first; @everyone last.
    roles: Role[];
    /// `name` null where nothing gives one; `keysChanged` as a member's.
    bans: { id: string; name?: string | null; keysChanged?: Member["keysChanged"]; reason: string }[];
    /// Hex identities the log holds an invite bound to.
    invited: string[];
    /// A conversation's members' home servers keep copies of it.
    replicasOnHomes: boolean;
    /// The servers its log names to keep copies of it besides members' homes.
    replicaServers: string[];
    verification: Verification;
    automod: AutomodRule[];
    /// Seconds until the wait level stops holding this member back (0: it doesn't).
    verifyWait: number;
    /// This member holds Manage Messages in some channel: reports reach them.
    moderates: boolean;
    /// Live invite links for anyone that reveal their code when used.
    revealingInvites: number;
    /// The member the owner offers the community to, hex.
    offeredTo: string | null;
    /// How long messages stay that are sent from now on, in seconds; 0: for
    /// good.
    messageTimer: number;
    mayChangeTimer: boolean;
    /// This member's permissions across the community.
    permissions: number;
    webhooks: Webhook[];
  } | null;
}

export interface ChatMessage {
  id: number;
  channel: number;
  sender: string;
  sentAt: number;
  /// When it was first sent (Unix seconds, before `sentAt`), as its sender's app
  /// says: only on one sent again because the server that took over lacked it.
  firstSentAt?: number;
  serverTime: number;
  text: string;
  /// Files sent with it, named to `openFile` by their place here.
  attachments: FileInfo[];
  /// Sent with a community state neither the server nor its sender could
  /// show.
  invalidState?: boolean;
  /// It mentions this member, once the community is known to tell.
  mention?: boolean;
  /// The thread it replies in, as its sealed text names it; null for a
  /// top-level message.
  thread?: ThreadRef | null;
  /// A forum post's title.
  title?: string;
  /// Its envelope's hash, base64url: what a reply or pin names it by.
  hash?: string;
  /// Replies to it as the server counted them, and the newest one's
  /// server time (Unix seconds), when it came in a page of history.
  replies?: number;
  lastReplyAt?: number;
  /// The newest of them this device or the server knows of.
  lastReply?: number;
  /// What the worker knows of its thread beyond the list.
  here?: ThreadHere;
  /// For one this page sent: the name it had while on its way.
  sentKey?: string;
  /// The automod rule it matches: shown hidden until asked for.
  held?: string | null;
  /// The automod rule its forum post title alone matches: an edit changes
  /// only the body, so this holds whatever the edit says.
  titleHeld?: string | null;
  /// How a reply, reaction or edit names this message (base64url); kept
  /// messages from before it was kept lack it.
  ref?: string;
  /// What it was before its server was put back and its sender's app sent it
  /// again: its first number, what a thread named it by, and whether it was
  /// read by then.
  was?: { id: number; hash?: string; read?: boolean };
  /// The id of the message this one answers.
  replyTo?: number;
  /// The `ref` of the message this one replies to, reacts to or edits: it
  /// counts only for the message of that id whose `ref` this is.
  targetRef?: string;
  /// The custom emoji its text names as `:name:`, carried with it.
  emoji?: CustomEmoji[];
  /// Link previews its sender's device made.
  previews?: LinkPreview[];
  /// Not shown as a message: a reaction to message `target`, or its
  /// removal.
  reaction?: { target: number; emoji: string; custom?: CustomEmoji; remove: boolean };
  /// Not shown as a message: new text for message `target`, which counts
  /// only from that message's own sender. `text`, `emoji` and `previews`
  /// are the new ones.
  edit?: { target: number };
  /// Not shown: its sender deletes message `target` for everyone, which
  /// `targetRef` names.
  deletion?: { target: number };
  /// What is left of a deleted message (deletions.ts): it said nothing.
  deleted?: boolean;
  /// Deleted on this device only.
  hidden?: boolean;
  /// How long it stays, in seconds, as its sender signed it (expiry.ts);
  /// absent for one that stays for good.
  disappearsAfter?: number;
  /// When this device first had it (Unix seconds, its own clock); absent
  /// where an app kept it that knew no such messages.
  received?: number;
  /// What is left of one that disappeared: only its place, for the replies
  /// that need it.
  disappeared?: boolean;
  /// This member's deletion of it waits to be sent.
  deleting?: boolean;
  /// This member's edit of it that waits to be sent, shown in its place.
  saving?: { text: string; emoji: CustomEmoji[]; previews: LinkPreview[] };
  /// This member's edit of it that wasn't taken, and why: its editor stands
  /// open with these words until they are saved or given up.
  unsaved?: { text: string; why: string };
  /// The server knows who sent it: this device sent it signed in.
  known?: boolean;
  /// A webhook's post its sender relayed: shown under the webhook's name.
  webhook?: number | null;
  /// Its sender sent it as a webhook's post, but there is no such webhook, or
  /// none they may relay: never shown as their own words. A `webhook` that is
  /// on the community's list no more is shown the same.
  webhookGone?: boolean;
  /// A command for this bot (hex), which only the bot can read.
  commandFor?: string | null;
  /// A conversation's call it stands for, from its sender: shown as a
  /// line of its own in place of `text`, which says the same in words.
  call?: CallNote | null;
}

/// What became of a call: no one answered its sender, or its sender
/// declined it.
export type CallNote = "missed" | "declined";

/// Unread messages in a channel, and how many of them mention this member
/// or answer in a thread they follow. In a muted one they don't make it unread.
export interface Badge {
  count: number;
  mentions: number;
  muted?: boolean;
}

/// Of a thread: the replies this device keeps (`replies`), and what its server
/// counted: `of` up to message `upTo` (Infinity where that isn't known), edits
/// of replies and reactions to them included, as it can't tell them apart. `all`: how many of those
/// are here.
export interface ThreadHere {
  replies: number;
  all: number;
  of: number;
  upTo: number;
}

/// A message as replies and pins name it: its server id and its
/// envelope's hash, so a server can't make them name another.
export interface ThreadRef {
  id: number;
  hash: string;
}

/// Pinned messages most a channel holds.
export const MAX_PINS = 50;
/// A forum post's title, in characters at most.
export const MAX_TITLE = 100;
/// The most characters of one message, as they show in its field.
export const MAX_LENGTH = 4000;

/// An emoji image a message carries: `image` is base64url bytes of
/// `type`, one of `IMAGE_TYPES`.
export interface CustomEmoji {
  name: string;
  type: string;
  image: string;
}

/// What a sender's device saw at a link in its text, so readers never
/// fetch it: `image` is base64url bytes of `imageType`, or empty.
export interface LinkPreview {
  url: string;
  title: string;
  description: string;
  site: string;
  imageType: string;
  image: string;
}


/// Image types shown in a message, when no larger than `IMAGE_MAX`. Every
/// other file is handed out as untyped bytes, so a file its sender labels
/// as a page never runs as one of the app's own.
export const IMAGE_TYPES = ["image/png", "image/jpeg", "image/gif", "image/webp"];
export const IMAGE_MAX = 20_000_000;
/// Sounds and videos a message plays, once asked to: likewise the only such
/// types a file is handed out as. A browser runs no code from any of them.
export const SOUND_TYPES = ["audio/mpeg", "audio/mp4", "audio/x-m4a", "audio/aac", "audio/ogg", "audio/wav", "audio/x-wav", "audio/webm", "audio/flac"];
export const VIDEO_TYPES = ["video/mp4", "video/webm", "video/ogg", "video/quicktime"];
/// Files one message carries at most.
export const MAX_FILES = 10;

/// Whether a file of `type` and `size` is shown in its message.
export function shownInline(type: string, size: number): boolean {
  return IMAGE_TYPES.includes(type) && size <= IMAGE_MAX;
}

export interface FileInfo {
  blob: string;
  name: string;
  type: string;
  size: number;
  /// The room to keep for a picture or video, in pixels, from the size its
  /// sender's app gave (pictures.ts `roomFor`); absent where it gave none
  /// that can be used.
  room?: { width: number; height: number };
}

export interface PendingMessage {
  /// Chosen by the page as it draws the message, and kept by the message
  /// sent (`ChatMessage.sentKey`).
  key: string;
  channel: number;
  /// The `ref` it has once sent, from when it is queued: what tells it from
  /// another with the same words.
  ref?: string;
  /// The thread root's id, for a reply.
  thread?: number;
  /// A forum post's.
  title?: string;
  text: string;
  /// When it was written, in Unix seconds.
  at: number;
  /// The files sent with it.
  files: Omit<FileInfo, "blob">[];
  replyTo?: number;
  emoji?: CustomEmoji[];
  previews?: LinkPreview[];
  failed: boolean;
  /// What it waits for here before it goes. Empty: for those of this person's
  /// before it, where slow mode lets one go at a time.
  waits?: {
    /// Its files to be uploaded, in bytes.
    files?: { sent: number; total: number };
    /// Slow mode, until then (Unix ms).
    until?: number;
    /// The person: the hidden data of these files can't be removed.
    stuck?: { id: string; name: string }[];
  };
  /// It failed and its files can't be had any more, as where the app was
  /// closed before they were uploaded: it is written again instead of sent
  /// again.
  filesGone?: true;
  /// It failed, but may have arrived, and the server couldn't tell another
  /// try from a new message: the account's keys were changed since.
  unsure?: true;
}

/// What is back in the composer of a message taken back.
export interface TakenBack {
  files: string[];
}

/// The code of a refusal as a message's files can't be had any more.
export const FILES_GONE = "FILES_GONE";

/// A file in the composer.
export interface UploadChip {
  id: string;
  channel: number;
  /// The thread it was added in, by its first message.
  root?: number;
  name: string;
  type: string;
  size: number;
  room?: { width: number; height: number };
  /// Sealed bytes sent, of `total`.
  sent: number;
  total: number;
  ready: boolean;
  /// What it says besides what it shows (hidden.ts): "goes" is taken out
  /// where `clean`; "stuck" can't be, so it isn't uploaded; the others say
  /// what stays in it. Absent where nothing is known.
  hidden?: "goes" | "stuck" | "stays-author" | "stays-camera";
  clean: boolean;
  /// Its hidden data is out for good: only its server has it, without.
  cleaned?: boolean;
  /// The person chose that this one goes as it is.
  asIs?: boolean;
  /// A song that keeps its title, artist, album, number and cover.
  song?: boolean;
}

export type Connection = "connecting" | "online" | "offline";

/// A server in the rail.
export interface ServerTab {
  host: string;
  /// Its community's name, once known.
  name: string | null;
  connection: Connection;
  /// It holds messages this device hasn't shown (not counted while it is
  /// the server shown).
  unread: boolean;
  /// Unread messages that mention this member, in all its channels.
  mentions: number;
  /// It notifies of something, so one new there is heard.
  heard: boolean;
  /// The account lives here.
  home: boolean;
  /// The account is a member of the community here, as far as this device
  /// knows: until the server answers, as it was when the app last ran (not
  /// while joining, nor where the app halted on meeting another community).
  member: boolean;
  /// It is, and the server has said so since the app was opened.
  confirmed: boolean;
  /// Why the account isn't in the community here, once that is known: it
  /// left, someone removed or banned it, it never joined, or it is out and
  /// this device can't tell why. "waiting": it takes part there under a member
  /// key that isn't on this device. Null while it is a member, is joining, or
  /// the server hasn't said.
  out: Out | null;
}

/// What a channel's list of messages leaves out of what this device keeps:
/// how many before message `from`, and the one hole it may have
/// (reading.ts), between message `after` and message `before`. A message
/// of an open thread may be in either.
export interface Span {
  from: number;
  before: number;
  gap: { after: number; before: number; count: number } | null;
  /// Of a forum instead, which is listed by posts (forum.ts).
  posts?: ForumSpan;
}

export interface ForumSpan {
  /// The last post listed, by when it was last written in and its number;
  /// null where all that are here are.
  until: [time: number, id: number] | null;
  /// How many posts are kept here, once that is known.
  total: number | null;
  /// What its server gave, by the numbers posts were last written in under.
  given: readonly Range[];
  asking: Asking;
}

/// What became of asking a server for more: it is on its way, didn't come, or
/// much was looked at and none of it can be shown ("unopened").
export type Asking = "asking" | "failed" | "unopened" | null;

/// What the list of an open thread leaves out, and what its server gave of it:
/// before, between and after those listed replies may be missing where it
/// didn't (ranges.ts).
export interface ThreadSpan extends Span {
  channel: number;
  root: number;
  given: readonly Range[];
  asking: Asking;
}

export type Out = "left" | "removed" | "banned" | "never" | "out" | "waiting";

/// Everything the page shows, pushed by the worker after each change:
/// the server rail, and the shown server's community.
export interface Screen {
  /// The server shown.
  host: string;
  servers: ServerTab[];
  connection: Connection;
  view: View | null;
  messages: Record<number, ChatMessage[]>;
  /// Those who wrote or are named in the messages and are no longer
  /// members, as last known, by id.
  former: Record<string, Former>;
  /// Each channel's unread messages, for channels that have any.
  badges: Record<number, Badge>;
  /// Messages fetched by id for a channel's pins or an open thread, beside
  /// its pages.
  loaded: Record<number, ChatMessage[]>;
  /// The open thread whose first message is known to be deleted or over, as
  /// `channel:root`. One that only isn't here is fetched.
  goneThread: string | null;
  /// Each channel's pinned messages, newest pin first, as the newest pin
  /// list of a member who may manage messages has them.
  pins: Record<number, ThreadRef[]>;
  pending: PendingMessage[];
  /// Files in the composer of the server shown.
  uploads: UploadChip[];
  ready: number[];
  /// Channels this device can read only once somebody else there is online.
  waiting: number[];
  /// Whom a channel waits for before this device can write there, where that
  /// takes more than a moment: another device of this account, or somebody
  /// else's here. Or the members `by` list this device as theirs, which can
  /// keep it out (none: they are gone).
  awaits: Record<number, "ownDevice" | "others" | { by: string[] }>;
  /// Changes that weren't made as the connection dropped, each until it was
  /// read ("changeLostRead"), the oldest first.
  changesLost?: string[];
  /// Changes made here are on their way still, or were as the connection
  /// dropped and the log hasn't said yet whether they were made.
  changing?: boolean;
  /// Channels with messages this device has no keys for yet: it gets them
  /// from another device that is open.
  lacking: number[];
  /// Channels with messages kept on this device before those shown.
  earlier: number[];
  /// What each channel's list leaves out, where someone has read back in it.
  spans: Record<number, Span>;
  threadSpan?: ThreadSpan | null;
  inviteLink: string | null;
  /// Offer the owner who just set the server up a test call.
  callCheck: boolean;
  /// The recovery key, until it is saved, and when this device drops it
  /// (Unix milliseconds).
  recovery: string | null;
  recoveryUntil: number;
  /// What this device has or knows of the recovery key: the key, not saved
  /// yet; a copy that only the password or passkey opens; one that they
  /// don't open any more; that it went unsaved; that the person has it; or
  /// nothing ("unknown"), as after linking.
  recoveryState: "plain" | "copy" | "shut" | "gone" | "held" | "unknown";
  /// The person typed it here while this device could show it, so it may come
  /// from here.
  recoveryTyped?: boolean;
  /// `Saved.accountUnsure`.
  accountUnsure?: boolean;
  /// The person wrote a message since their account was made here.
  wrote: boolean;
  /// The last copy of it here came to its end, and nobody was told yet.
  recoveryLost?: boolean;
  /// What opens the copy that is left once the key goes, where there is one.
  recoveryCopied: "password" | "passkey" | null;
  /// Whether the recovery key opens what the home keeps for the account:
  /// "unknown" until this device stored it there itself, "signedOut" while
  /// it can't, its sign-in at the home having lapsed.
  vaultLocked: "yes" | "unknown" | "signedOut";
  /// Where the account couldn't have the name it was to have: that name, and
  /// its address now. `moved`: it had the name before it moved.
  renamed: { from: string; address: string; moved: boolean } | null;
  /// The communities where a key change can't replace this account's
  /// member key, as far as this device knows.
  stuckIn: string[];
  /// The communities where somebody else may be using this account's member
  /// key. `stays`: a key change can't replace it there.
  keyTakenIn: { name: string; stays: boolean }[];
  /// A standing problem with the account (not the server), shown until it
  /// clears.
  warning: string | null;
  /// `warning` tells of something that is over, and goes once read.
  warningEnds: boolean;
  /// `warning` says that the messages kept on this device are damaged, which
  /// `repairMessages` mends: "torn", some of them can perhaps be read still;
  /// "shut", none can.
  repairable: "torn" | "shut" | null;
  /// `warning` says that nothing can be stored on this device, so the app
  /// connects to no server for now: as the device is full, or for something
  /// else.
  storageFails: "full" | "other" | null;
  /// What ends `warning`: signing in to the account on this device, or
  /// making it again at a home that doesn't have it any more.
  signIn: "again" | "anew" | null;
  /// The home was set up anew since it had this account, so nothing of the
  /// account is there and it can't come back with a backup. Not while the
  /// account is a member of the community there now: it joined that since.
  startedOver: boolean;
  notice: string | null;
  /// Why this server was stopped, when it serves another community than
  /// the one this account joined there. Nothing reconnects to it.
  halted: string | null;
  /// Why the join under way here isn't through yet, while it is tried again.
  joinWaits: string | null;
  /// This device's clock kept it out, as the notice says: it joins again by
  /// itself soon, or when asked to.
  joinsAgain: boolean;
  /// What to do where its server keeps this device out: it is private, and no
  /// door known here leads in.
  shutOut?: string;
  /// Why each move under way isn't through yet, by the server it goes to,
  /// while it is tried again.
  moveWaits: Record<string, string>;
  /// How many failures were reported, so screens showing a change before
  /// it lands can drop it when one is refused.
  failures: number;
  /// Open reports for this moderator, newest first; null until fetched.
  reports: Report[] | null;
  /// Those closed, newest first, until 30 days after they were filed.
  closedReports: Report[];
  /// Home is shown in place of a server.
  atHome: boolean;
  /// People this account verified, and the key changes of friends and
  /// verified people not yet acknowledged.
  contacts: Contacts;
  blocked: Blocked;
  /// The levels and mutes chosen, by place (levels.ts); none that ended.
  places: Record<string, PlaceChoice>;
  home: HomeScreen | null;
  /// This account's own status.
  status: OwnStatus | null;
  /// What the person chose under "Make this stricter".
  strict: Strict;
  notify: NotifyState | null;
  /// Copies of the community shown on its server's network, offered to a
  /// member who may manage it where the app writes them and its server
  /// keeps them; null otherwise.
  copies: CommunityCopies | null;
  /// The community shown has moved, or moved back: its webhooks and bots
  /// stayed with what it was on the server it began on.
  moved: boolean;
}

/// What notifies a device about a server's messages.
export type WakeLevel = "all" | "mentions" | "none";

/// A place's own choice: `muted` as `PlaceEntry.until`, null while it isn't.
export interface PlaceChoice {
  level: WakeLevel | null;
  muted: number | null;
}

/// Whether the home took this device's push address; `later`: it couldn't
/// just now, and may still have an earlier one; `again`: it is another
/// account's, so the phone needs a new one.
export type PushTaken = "yes" | "no" | "later" | "again";

/// This device's notification settings.
export interface NotifyState {
  on: boolean;
  /// Notifications show the message's text.
  text: boolean;
  /// By server host, the level where nothing is chosen in a channel; a
  /// server not listed is "mentions".
  levels: Record<string, WakeLevel>;
  /// Pushes reach this device with the app closed, or why they don't
  /// (null while unasked).
  push: { on: true } | { on: false; problem: string } | null;
  /// Servers and conversations whose server refused this device's
  /// wake: they send no pushes.
  refused: string[];
}

export interface Contacts {
  /// Hex identity keys.
  verified: string[];
  changed: KeyChange[];
}

/// People this account blocked.
export interface Blocked {
  /// Every hex key they are known by, as members are named.
  keys: string[];
  people: { identity: string; name: string; address?: string; since: number }[];
}

/// A person's identity key changed: shown until acknowledged.
export interface KeyChange {
  /// Their new hex identity key, and the one before.
  identity: string;
  old: string;
  name: string;
  /// Nothing is sent in their direct conversation until this is
  /// acknowledged: they had been `verified`, or the person chose so for every
  /// friend.
  hold: boolean;
  verified: boolean;
}

/// Two sources name different keys for `address` (keyChecks.ts): `held`, which
/// this account goes by, and `seen`, both hex.
export interface ShownDoubt {
  address: string;
  name: string;
  held: string;
  seen: string;
  from: Source;
  /// The friend whose key `held` is (base64url), if one's.
  friend: string | null;
}

/// What a server's machine says of itself. Times in Unix seconds, 0 or ""
/// where not known, null where there is nothing to tell.
export interface HostState {
  /// The server's clock as it answered.
  now: number;
  written: number;
  backup: number;
  /// Nothing was written, or no backup made, for longer than it should be.
  stale: boolean;
  backupFailed: { at: number; reason: string } | null;
  copyFailed: { at: number; reason: string } | null;
  /// The version it runs, and a newer one that is out.
  runs: string;
  newer: string;
  updatesAtNight: boolean;
  updateFailed: { at: number; version: string } | null;
  /// When a nightly update last ended before the new version was started.
  updateStuck: number;
  undone: number;
  /// Servers that are back and may go on with a community that was taken
  /// over here. `name` is the community's as this device has it, never the
  /// server's word.
  goesOnAt: { domain: string; space: string; name?: string }[];
  gap: { from: number; until: number } | null;
  /// Percent of the fuller disk.
  diskUsed: number;
  /// When backups were last copied to another machine; whether they are on
  /// another's disk anyway.
  copied: number;
  away: boolean;
  /// Backed up each night, and encrypted; null where the machine doesn't say.
  nightly: boolean | null;
  encrypted: boolean | null;
  /// "03:30", by the machine's clock, and how many weeks one of each is kept.
  backupAt: string;
  backupWeeks: number;
  calls: "ok" | "down" | "off" | "";
  /// It stays on its version since a rollback.
  held: boolean;
  /// An address of the owner's is told of trouble.
  notice: boolean;
  /// Since when it couldn't be told which versions are out.
  blindSince: number;
  /// The version that comes next, when it installs itself, how many days one
  /// waits, and how many nights calls put it off.
  offer: string;
  offerDue: number;
  updateDays: number;
  callNights: number;
  /// The machine does what the app asks (`hostState` with a wish), what was
  /// asked and isn't done yet, and when there was nothing to install.
  hears: boolean;
  backupAsked: boolean;
  updateAsked: boolean;
  askedNothing: number;
  /// When the certificate ends, once it should have been renewed and wasn't.
  certificateEnds: number;
}

/// How a server named to keep a copy of a community says its copy is;
/// `unknown` where it doesn't answer.
export type CopyState = "ready" | "copying" | "none" | "unknown";

export interface CommunityCopies {
  /// The server hosting it now.
  hub: string;
  /// The servers in a network with its server that keep copies of
  /// communities, and are not yet named.
  network: string[];
  /// The servers its log names to keep copies of it, but the one it is on.
  named: string[];
  /// Live invite links for anyone that reveal their code: revoked first.
  revealing: number;
  /// The servers it may move to: those named that keep copies of
  /// communities.
  moveTo: string[];
}

export interface Friend {
  identity: string;
  /// `identity` in hex, as members are named.
  hex: string;
  address: string;
  name: string;
  /// The direct conversation, once there is one.
  conversation: string | null;
  /// An answer or invite to them waits to be delivered.
  waiting: boolean;
}

export interface FriendRequest {
  /// The inbox item's id.
  id: number;
  identity: string;
  /// `identity` in hex, as members are named.
  hex: string;
  address: string;
  name: string;
  sentAt: number;
}

export interface ConversationTab {
  key: string;
  name: string;
  kind: "direct" | "group";
  /// As `ConversationScreen.replaced`.
  replaced: boolean;
  /// It holds messages this device hasn't shown, while it isn't shown.
  unread: boolean;
  /// Its unread messages, and those that mention this member.
  count: number;
  mentions: number;
  /// Muted: its messages make it neither unread nor heard.
  muted: boolean;
  /// It notifies of every message, so one new there is heard.
  heard: boolean;
  /// Its call, while one is under way.
  call: ConversationCall | null;
  /// In a direct conversation: the other person, where it is known.
  other: Presence | null;
}

export interface ConversationCall {
  /// The text channel the call belongs to.
  channel: number;
  /// Who is in it, other than this account, by name, and the first one's
  /// address.
  names: string[];
  address?: string;
  /// This account is in it, on any device.
  mine: boolean;
  /// As Channel.callStarted.
  startedAt: number | null;
  /// This member may join it.
  canConnect: boolean;
  canSpeak: boolean;
  canVideo: boolean;
  canShareScreen: boolean;
}

/// A conversation as shown: one text channel among a few people.
export interface ConversationScreen {
  key: string;
  name: string;
  kind: "direct" | "group";
  /// In a direct conversation: the hex key of the other person, blocked.
  blocked: string | null;
  connection: Connection;
  view: View | null;
  messages: Record<number, ChatMessage[]>;
  pending: PendingMessage[];
  uploads: UploadChip[];
  ready: number[];
  /// As `Screen.waiting`, `Screen.earlier` and `Screen.spans`.
  waiting: number[];
  awaits: Screen["awaits"];
  changesLost?: string[];
  lacking: number[];
  earlier: number[];
  spans: Record<number, Span>;
  notice: string | null;
  /// Its server has been out of reach for a week, or it was replaced:
  /// read-only, from what this device kept.
  gone: boolean;
  /// Another conversation took its place: kept listed until removed.
  replaced: boolean;
  /// A group this account was added to and isn't in: "waiting" until its
  /// server takes the join, "refused" once it didn't. Null otherwise.
  joining: "waiting" | "refused" | null;
  /// In a group: hex identities invited and not yet in it.
  invited: string[];
  /// Names for whoever wrote here, by hex identity, as this device last
  /// knew them: who it saw in it, this account, and every friend of this
  /// account, who may never have been in it.
  people: Record<string, { name: string; address?: string }>;
  /// The server it is on now, by name, and the others it may move to:
  /// its members' homes.
  host: string;
  moveTo: string[];
  /// Its members' homes but the server it is on: the servers that may
  /// keep copies of it.
  homes: string[];
  /// This account's home keeps a copy of it, read while its server can't
  /// be reached.
  keptAtHome: boolean;
  /// The servers in a network with the server it is on, which can keep
  /// copies of it once its log names them.
  network: string[];
  /// While its server (this name) can't be reached: its history is read
  /// from a copy, the one this account's home keeps unless `readFrom`
  /// names another server, and nothing can be sent.
  reading: string | null;
  /// In a direct conversation: the other person's key change, until
  /// acknowledged.
  keyChange: KeyChange | null;
  /// With `reading`: the server keeping the copy read, where it isn't
  /// this account's home.
  readFrom: string | null;
}

/// A person's profile, as their app sealed it and their messages' key
/// opened it.
export interface Profile {
  status: string;
  about: string;
  /// A small picture, of `pictureType` (PNG, JPEG or WebP).
  picture: Uint8Array | null;
  pictureType: string | null;
}

/// Limits on a profile, which its app keeps to.
export const PROFILE_STATUS_MAX = 100;
export const PROFILE_ABOUT_MAX = 600;
export const PROFILE_PICTURE_MAX = 24 * 1024;
export const PROFILE_PICTURE_TYPES = ["image/webp", "image/png", "image/jpeg"];

/// Something done to the account, once or more: the last one's time and
/// device, by the name that device gave itself (empty: none; null: it isn't
/// on the account's list).
export interface AccountChange {
  ids: number[];
  at: number;
  device: string | null;
}

/// What became of `deleteAccount`: the communities and groups that go on
/// listing the account, or, with nothing done, the servers whose community
/// this device can't read now.
export type Deleted = { deleted: true; listing: string[] } | { deleted: false; unread: string[] };

/// What shows that the person has a way into their account.
export type WayIn =
  | { password: string }
  | { recovery: string }
  | { passkey: { credential: unknown }; ceremony: string };

/// The account's passkeys (Unix seconds), and whether it has a password too.
export interface OwnPasskeys {
  passkeys: { id: string; created: number }[];
  password: boolean;
}

/// Where the account is signed in, as its home says. `device`, where that
/// sign-in showed that it is this one; else it only `claims` to be one of
/// the account's devices, or names none that is. Times in seconds.
export interface SignedIn {
  id: number;
  device: string | null;
  claims: string | null;
  current: boolean;
  created: number;
  used: number;
  /// The device that signed it in, by its key.
  linkedBy: string | null;
}

export interface HomeScreen {
  friends: Friend[];
  requests: FriendRequest[];
  /// Friend requests sent and not yet answered.
  asked: { identity: string; address: string; name: string; waiting: boolean }[];
  /// People whom two sources know by different keys, until answered.
  keyDoubts?: ShownDoubt[];
  conversations: ConversationTab[];
  conversation: ConversationScreen | null;
  dmsAtHome: boolean;
  /// The devices this account's identity document lists, oldest first.
  devices: { device: string; label: string; issuedAt: number; current: boolean }[];
  /// This account's address, which names its home, and its display name.
  address: string;
  displayName: string;
  /// Where the account moved, when its address names another server than
  /// this device's home: the device stops writing there and shows how to
  /// sign in at the new home. `untold`: its old home, this device's, still
  /// names the old address and can't be told from here.
  moved: { address: string; host: string; untold: boolean } | null;
  /// The password changes another device made that this one hasn't
  /// answered.
  passwordChanged: AccountChange | null;
  /// The sign-ins since this device's own that it hasn't answered.
  newSignIns: AccountChange | null;
  /// The passkeys other devices added and removed since.
  passkeyAdded?: AccountChange | null;
  passkeyRemoved?: AccountChange | null;
  /// A new password asked for without the old one, from `at` on, which
  /// counts from `due` on (Unix seconds): by this device (`mine`), or by the
  /// one that calls itself `device`.
  passwordWaiting?: { at: number; due: number; mine: boolean; device: string | null } | null;
  /// A change this device heard of and its home has no word of: the person
  /// is asked. `address`, where it moves the account; `removed`, that it
  /// takes this device off the account.
  heardMove: { address: string | null; removed: boolean } | null;
  /// When the account's saved lists last changed, on any device (Unix ms);
  /// null until its home has said.
  listsChangedAt: number | null;
  /// The same as this device signed in, while the person hasn't read it.
  listsFrom: number | null;
  /// This device was locked at the home the account moved from, and isn't
  /// here, until the person has read so.
  lockLeft?: true;
  /// The vault's items of which neither the home nor this device has the
  /// newest copy known, and what the person knows them as; null where there
  /// are none.
  lacking: { items: string[]; names: string } | null;
  /// This device heard that the account's keys were changed, and no home of
  /// the account has word of it: the person is asked.
  heardKeys: boolean;
  /// How the machine of the account's own server is doing, for the owner of
  /// that server's community, where the server says.
  hostState?: HostState;
  /// For another administrator there: something has been wrong with it for a
  /// week, and only its owner, called so, can mend it.
  needsOwner?: { owner: string };
  /// The account has no password: only its passkeys sign in to it, which the
  /// desktop app can't use, nor every Android phone.
  noPassword?: true;
  /// Devices off the account that nobody told to delete what they kept.
  signedOut: { device: string; label: string }[];
  /// The friends who can give the account back, and whom it helps.
  helpers?: HelpersScreen;
  notice: string | null;
}

/// `key` goes into `slot` of `device`'s keys in LiveKit's keyring.
export interface KeyPut {
  device: string;
  slot: number;
  key: string;
}

/// Another device in a call's room, with what has been so for a few seconds.
export interface CallPerson {
  device: string;
  /// The member's hex identity, where the log says whose it is.
  identity: string | null;
  /// The log doesn't let it into the call: this device's sound doesn't go to it.
  shutOut: boolean;
  /// This device can't hear it.
  unheard: boolean;
  /// It may not hear this device: it hasn't said that it has the key.
  unhearing: boolean;
}

/// What a call's engine says, for the page that holds LiveKit's room.
/// `where` is the server's host for a community channel, or the
/// conversation's key. Devices and keys are unpadded base64url; members
/// are hex identities.
export type CallEvent =
  | { type: "callToken"; channel: number; url: string; token: string; room: string }
  /// Keys to put into the keyring, in this order. Of this device's own, the last
  /// is what it sends by.
  | { type: "callKeys"; channel: number; puts: KeyPut[] }
  /// The other devices in the call's room: all of them, each time that changes.
  /// `me` is this account's identity.
  | { type: "callPeople"; channel: number; me: string; people: CallPerson[] }
  | { type: "callLeft"; channel: number; message: string }
  /// Someone declined the conversation's call; `mine`: this account, on any
  /// of its devices. `at`: when, by the server's clock (Unix ms).
  | { type: "callDeclined"; channel: number; mine: boolean; at: number };

/// What is written in a field and not yet sent. Of its files only how many
/// there were: they are the person's own, and were never copied here.
export interface Draft {
  /// With its mentions as a message carries them.
  text: string;
  /// A forum post's.
  title?: string;
  replyTo?: Pick<ChatMessage, "id" | "sender" | "ref" | "webhook" | "webhookGone">;
  files?: number;
  /// Of an edit under way: `saying` (drafts.ts) of what the message said as
  /// it was begun.
  began?: number;
  /// Not a field's, but an edit not taken yet, or not at all: the worker's
  /// own (`KeptEdit`).
  ref?: string;
  sent?: string;
  sendId?: string;
  why?: string;
  tab?: string;
  /// Of a change that wasn't made: when it was told (Unix ms).
  at?: number;
}

export type Push =
  /// The worker's script runs.
  | { type: "running" }
  /// What changed of the screen (changes.ts).
  | { type: "screen"; change: Change }
  /// Every profile this device could open, by address, whenever one changes.
  | { type: "profiles"; profiles: Record<string, Profile> }
  /// The drafts this device kept, by key, before any screen.
  | { type: "drafts"; drafts: Record<string, Draft> }
  /// The emoji last used on this device, likewise.
  | { type: "emoji"; used: string[] }
  /// A system notification to show, while the page isn't looked at.
  | { type: "notify"; title: string; body: string; tag: string; place: string; conversation: boolean; message: number }
  /// Message `message` of `place` was deleted: its notification goes.
  | { type: "unnotify"; place: string; message: number }
  | { type: "call"; where: string; event: CallEvent }
  /// This device was removed from its account, or the account's keys
  /// were changed on another device, and it kept nothing; `copy`: but perhaps the
  /// app's copy of damaged storage, which couldn't be deleted just then.
  | { type: "removed"; keysChanged: boolean; copy: boolean }
  /// An account left this device, and what is stored of it isn't deleted yet:
  /// what to tell the person of that, null once it is. `stay`: only while the
  /// app stays open is it gone on with.
  | { type: "leaving"; says: string | null; stay?: boolean }
  /// An account leaves this device, or had left it before this start: that none
  /// is here is no loss.
  | { type: "left" }
  /// Another tab locked this device: reload into the unlock screen.
  | { type: "reload" }
  /// There is room again after a full disk, but this worker can't store any
  /// more: another is to do it for it, and then the page starts anew.
  | { type: "anew" }
  /// The server is now asked to make the account that moves here.
  | { type: "making" }
  /// The start puts messages back that a repair cut short had saved, and is
  /// that far, 0 to 1.
  | { type: "puttingBack"; part: number }
  /// The app has yet to look at what is stored here (`is`), for a while now.
  | { type: "checking"; is: boolean }
  /// Asks the page to call the system's key store, and answer by
  /// `systemAnswer`.
  | { type: "system"; id: number; call: KeyStoreCall; bytes?: Uint8Array }
  /// Has the page start or end a worker that cleans a file (cleaning.ts),
  /// and answer by `cleanAnswer`.
  | CleanCall;

/// What `init` answers: whether an account is kept here, or how to
/// unlock the device that keeps it.
/// A kept message that matched, with what is shown beside it.
export interface FoundMessage extends SearchHit {
  /// `where` is a conversation, not a community.
  conversation: boolean;
  /// The community's or conversation's name.
  place: string;
  channelName: string | null;
  /// Who sent it, and the webhook it is a relayed post of.
  name: string;
  relayed: string | null;
}

export interface SearchReply extends SearchResult {
  hits: FoundMessage[];
  /// The time of the oldest message looked through, if any.
  since: number | null;
  /// The account has other devices, which may keep other messages.
  others: boolean;
}

export type InitReply = Opened | { locked: LockedWays };

/// `kept`: what this device remembers of where the person was.
/// `fresh`, without an account: none was ever here since the browser made this
/// device's storage, or what is here went back to before a damage. `copy`: where the desktop app keeps what was stored
/// before, which was damaged, and when that goes by itself. `damaged`: what was here couldn't
/// be mended, and was opened all the same.
export type Opened = { account: boolean; kept?: Remembered; fresh?: boolean; copy?: { at: string; until?: number }; damaged?: boolean };

/// What the app shows: a community's channel, or Home with a conversation
/// (null: friends).
export type Spot = { host: string; channel: number } | { conversation: string | null };

export interface Remembered {
  /// The place to open at.
  place: Spot | null;
  /// Places by the id the page's history names them by, oldest first.
  steps: [string, Spot][];
}

/// The ways a locked device opens: its PIN's kind, and its passkey's
/// credential and the lock's salt (base64url).
export interface LockedWays {
  /// With remote wipe on: the home that must be reached to unlock.
  remote?: string;
  pin?: { digits: boolean };
  passkey?: { credentialId: string; salt: string };
  /// A finger or face the phone knows, by what it sealed (base64url).
  finger?: { sealed: string };
  /// Signing in to the account does.
  account?: true;
  /// The system's key store had a part in opening it, and gave nothing.
  store?: { kind: KeyStoreKind | null; error: KeyStoreError };
  /// The system's key store keeps its key, or did when it was locked.
  kept?: true;
  /// What is stored here went back to before a damage, and so did the lock.
  back?: true;
}

/// How a device was opened with its account's password. `ask`: the PIN or
/// password it asks for each time can be set anew now.
export type OpenedByAccount = Opened & { ask: boolean; wrongTries: number; totalTries: number };

/// A passkey made to lock this device, with its PRF output.
export interface LockPasskey {
  credentialId: string;
  salt: string;
  prf: string;
}

/// What `lockState` answers.
export interface LockState {
  pin: boolean;
  /// That is a PIN, of digits only.
  digits: boolean;
  passkey: { credentialId: string; salt: string } | null;
  /// A finger or face opens it too.
  finger?: true;
  /// Something is asked for each time the app opens.
  asks: boolean;
  /// Signing in to the account opens this device too.
  account: boolean;
  idle: number | null;
  /// Remote wipe is on.
  remote: boolean;
  /// Remote wipe can be turned on here: signed in on the home's own site.
  remoteOffered: boolean;
  /// Set while messages kept here still wait for room to be sealed under this
  /// lock's key: the bytes to free, null where the app can't tell.
  short?: number | null;
}

/// What `systemState` answers, or null where the store isn't offered.
export interface SystemState {
  kind: KeyStoreKind | null;
  state: KeyStoreState;
  /// With `room`: the bytes to free, null where the app can't tell the room.
  short?: number | null;
}

/// Whether the system's key store keeps this device's key:
///   used        it does
///   waits       from the next start of the app on
///   none        there is none here
///   failed      it, or the account's server, didn't do its part this time
///   signedOut   not before the person signed in again
///   password    not before they entered their account's password here
///   own         not before they entered the device's own, as the account has none
///   noPassword  not before they set one, as neither has any
///   moved       not here: the account is another server's now
///   passkey     not while a passkey locks this device
///   room        not before the disk has more room
export type KeyStoreState = "used" | "waits" | "none" | "failed" | "signedOut" | "password" | "own" | "noPassword" | "moved" | "passkey" | "room";

export interface Envelope {
  id: number;
  request: Request;
  /// The community the page showed as it asked, which another may have
  /// taken the place of since.
  on?: string;
}

export interface ReplyEnvelope {
  id: number;
  reply: Reply;
}

/// How the worker's notice starts when it tells of a report that went
/// well: the one notice that isn't a problem (ui/Notice.tsx).
export const REPORTED = "Reported to ";
