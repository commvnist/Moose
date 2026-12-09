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
  | { op: "recoverySaved" };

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
}

export interface View {
  me: string;
  member: boolean;
  community: {
    name: string;
    channels: Channel[];
    categories: Category[];
    members: Member[];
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
