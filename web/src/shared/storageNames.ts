// The names under which pages keep something in localStorage or sessionStorage:
// each once, and each for one file only, or two uses overwrite each other
// (tests/storage-names.spec.ts). One that a release had stays as it is, or what
// people have there is lost.

// On this device, until its account is signed out here:

/// That an account of this server is on this device; a cookie's name too.
export const HAD_ACCOUNT = "moose.hadAccount";
/// The theme and the size of texts.
export const APPEARANCE = "moose.appearance";
/// Which sounds play.
export const SOUNDS = "moose.sounds";
/// The microphone, the speaker and how they are used in calls.
export const VOICE = "moose.voice";
/// How loud each person is in calls.
export const CALL_VOLUMES = "moose.callVolumes";
/// Whether links are shown with a preview.
export const PREVIEWS = "moose.previews";
/// This device's own custom emoji.
export const OWN_EMOJI = "moose.emoji";
/// The skin tone picked for emoji.
export const EMOJI_TONE = "moose.emoji.tone";
/// Which notices were put off, and until when.
export const NOTICES = "moose.notices";
/// The forums that are sorted by when their posts were sent.
export const FORUM_SORT = "moose.forumSort";
/// Since when this browser was to say that it deletes what isn't visited, and
/// whether that was ever in sight.
export const FORGETS_TOLD = "moose.forgetsTold";
/// That the offer to turn notifications on was answered, or isn't needed.
export const NOTIFY_OFFER = "moose-notify-offer";
/// When the question for a password was put off.
export const PASSWORD_LATER = "moose.passwordLater";
/// What was read of the state of the server's machine.
export const MACHINE = "moose.machine";
/// The steps the card for a new community has shown, and until when it is put off.
export const SETUP = "moose.setup";
/// That the step about this device's data was opened or put away.
export const DATA_SEEN = "moose.dataSeen";
/// The servers whose owner put away the step about another administrator.
export const ADMIN_SEEN = "moose.adminSeen";
/// Which account leaves this device, until what is stored of it is gone.
export const LEAVING = "moose.leaving";

// In one tab, over a page that is loaded anew:

/// That a page whose release is gone was loaded again, until the app opens.
export const RELOADED = "moose.reloaded";
/// When the page last started anew as there was room again.
export const ANEW = "moose.anew";
/// That it was loaded for that just now.
export const ANEW_NOW = "moose.anew.now";
/// That the person pressed "Reload" on a page that said something was wrong.
export const PRESSED = "moose.reloadPressed";
/// That they said they didn't sign out, where the page couldn't tell.
export const STAYS = "moose.stays";
