// Messages between the page and the worker that holds the keys. The page
// never sees a secret other than a passkey's PRF output, which only the
// page can obtain and which it hands straight to the worker.

/// What lets a new account in: the setup link's token or an invite code.
export type Admission = { claimToken: string } | { inviteCode: string };

export type Request =
  | { op: "init" }
  | { op: "preview"; inviteCode: string }
  | { op: "passkeyStart"; displayName: string; admission: Admission; communityName?: string }
  | { op: "passkeyFinish"; credential: unknown; prfOutput: string; credentialId: string }
  | { op: "passwordRegister"; displayName: string; admission: Admission; communityName?: string; password: string }
  | { op: "send"; channel: number; text: string }
  | { op: "act"; action: Action }
  | { op: "createInvite"; hours: number; maxUses: number }
  | { op: "audit" }
  | { op: "recoverySaved" };

/// A change to the community the member asks for; members are hex
/// identity keys and permissions bit sets.
export type Action =
  | { kind: "createCategory"; name: string }
  | { kind: "createChannel"; name: string; voice?: boolean; category?: number }
  | { kind: "editChannel"; channel: number; name?: string; topic?: string; category?: number; position?: number; synced?: boolean }
  | { kind: "editCategory"; category: number; name?: string; position?: number }
  | { kind: "deleteMessage"; channel: number; id: number }
  | { kind: "deleteChannel"; channel: number }
  | { kind: "deleteCategory"; category: number }
  | { kind: "createRole"; name: string; color?: number; permissions?: number }
  | { kind: "editRole"; role: number; name?: string; color?: number; permissions?: number; hoist?: boolean }
  | { kind: "deleteRole"; role: number }
  | { kind: "setMemberRoles"; member: string; roles: number[] }
  | { kind: "setOverwrite"; channel: number; role?: number; member?: string; allow: number; deny: number }
  | { kind: "kick"; member: string }
  | { kind: "ban"; member: string; reason?: string }
  | { kind: "unban"; member: string }
  | { kind: "timeout"; member: string; until: number }
  | { kind: "setNickname"; member: string; nickname: string }
  | { kind: "rename"; name: string };

export type Reply =
  | { ok: true; value?: unknown }
  | { ok: false; message: string; code?: string };

export interface Channel {
  id: number;
  name: string;
  topic: string;
  kind: "text" | "voice";
  category: number | null;
  position: number;
  canView: boolean;
  canSend: boolean;
  canManageMessages: boolean;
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
}

export interface AuditEntry {
  sequence: number;
  author: string;
  authorName?: string | null;
  time: number;
  kind: string;
  target?: string;
  targetName?: string | null;
}

export interface Category {
  id: number;
  name: string;
  position: number;
}

export interface Member {
  id: string;
  name: string;
  address: string;
  nickname: string;
  owner: boolean;
  roles: number[];
  timeoutUntil: number;
  online: boolean;
}

export interface View {
  me: string;
  member: boolean;
  /// Was a member and was removed (or left).
  removed: boolean;
  community: {
    name: string;
    channels: Channel[];
    categories: Category[];
    members: Member[];
    /// Highest first; @everyone last.
    roles: Role[];
    bans: { id: string; name?: string | null; reason: string }[];
    /// This member's permissions across the community.
    permissions: number;
    /// `channel`: one overwrites can change.
    permissionNames: { value: number; name: string; channel: boolean }[];
  } | null;
}

export interface ChatMessage {
  id: number;
  channel: number;
  sender: string;
  sentAt: number;
  serverTime: number;
  text: string;
  /// Sent with a community state neither the server nor its sender could
  /// show.
  invalidState?: boolean;
}

export interface PendingMessage {
  key: number;
  channel: number;
  text: string;
  failed: boolean;
}

export type Connection = "connecting" | "online" | "offline";

/// Everything the page shows, pushed by the worker after each change.
export interface Screen {
  connection: Connection;
  view: View | null;
  messages: Record<number, ChatMessage[]>;
  pending: PendingMessage[];
  ready: number[];
  inviteLink: string | null;
  recovery: string | null;
  notice: string | null;
  /// A standing warning about the server, shown until it clears.
  banner: string | null;
  /// How many failures were reported, so screens showing a change before
  /// it lands can drop it when one is refused.
  failures: number;
}

export type Push = { type: "screen"; screen: Screen };

export interface Envelope {
  id: number;
  request: Request;
}

export interface ReplyEnvelope {
  id: number;
  reply: Reply;
}
