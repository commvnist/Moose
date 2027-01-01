// This browser's saved account, and the messages it received, encrypted
// at rest.
//
// Everything is sealed with AES-GCM under one storage key. Until the
// person locks this device, that key is one the browser generated as
// non-extractable and keeps in the same profile: page scripts can use it
// but never export it, which guards against scripts taking the data away,
// not against a copy of the profile on disk. Once locked, the storage key
// is kept only wrapped, under a key a PIN or password gives (through
// Argon2id), so a copy opens nothing without it (docs/design/0003). In the
// apps it can also be wrapped under a secret that the system's key store
// seals, and under one in the account's vault.

export {
  StaleKey,
  isFull,
  StorageClosed,
  isHeld,
  Leftover,
  storageFailed,
  saysDamage,
  READS_EMPTY,
  OPENS_NOT,
  wasAborted,
  NoRoom,
} from "./store/connection";
export type { Damage } from "./store/connection";
export { sameBytes } from "./store/seal";
export type { Sealed } from "./store/seal";
export {
  RemoteWrong,
  LockGone,
  AuthMissing,
  WrongUnlock,
  IDLE_MINUTES,
  systemPinSecret,
  fingerSecret,
  sha256,
} from "./store/lock";
export type {
  PinWay,
  DeviceWay,
  PasskeyWay,
  SystemWay,
  SystemPinWay,
  FingerWay,
  AccountWay,
  Way,
  NewWay,
  Proof,
  NextWays,
  SystemSeal,
  Trial,
  Remote,
  Lock,
  LockInfo,
  DeviceKey,
} from "./store/lock";
export type { KeptMessage, Place } from "./store/rows";
export type { SearchPlace, SearchHit, SearchResult } from "./store/searchIndex";
export { HISTORY_LIMIT, edits, takenOver, sideOf, Held, FILES_LIMIT, History } from "./store/history";
export type { Unwritten, SomePosts, ListedPost, Page, Kept, KeptReplies, Expired } from "./store/history";
export { socialDefaults, Store, changePushNames } from "./store/account";
export type {
  SavedServer,
  ListEntry,
  MemberEntry,
  FriendEntry,
  VerifiedEntry,
  BlockedEntry,
  KeyNotice,
  ConversationEntry,
  SavedSpace,
  OutboxItem,
  Saved,
  SavedNotify,
  Anew,
  ReadMarks,
  KeptKeyChange,
  KeptUnsent,
  KeptPublication,
  StoredFile,
  Written,
  Waits,
  Gone,
  WrittenChanges,
  WrittenBy,
  HandedOver,
  Leaves,
} from "./store/account";
