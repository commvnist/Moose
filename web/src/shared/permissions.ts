// What each permission is called, what it lets someone do and where it
// applies. The bits are fixed by the signed log's format. Those nothing
// checks yet (20 and 36 to 39) are left out: switching one on would do
// nothing. A role or channel that holds one keeps it.

import type { Community } from "./protocol";

// Permission bits the app itself checks.
export const P = {
  administrator: 1n << 0n,
  manageServer: 1n << 1n,
  manageRoles: 1n << 2n,
  manageChannels: 1n << 3n,
  viewAuditLog: 1n << 4n,
  createInvite: 1n << 5n,
  changeNickname: 1n << 6n,
  manageNicknames: 1n << 7n,
  kickMembers: 1n << 8n,
  banMembers: 1n << 9n,
  timeoutMembers: 1n << 10n,
  viewChannel: 1n << 16n,
  sendMessages: 1n << 17n,
  readMessageHistory: 1n << 18n,
  attachFiles: 1n << 19n,
  manageMessages: 1n << 22n,
  connect: 1n << 32n,
  speak: 1n << 33n,
} as const;

export interface Permission {
  bit: bigint;
  name: string;
  about: string;
  group: "General" | "Text" | "Voice";
  /// The kinds of channel it can be set for; none if for the community only.
  channels: ("text" | "voice")[];
}

const of = (at: number, group: Permission["group"], channels: Permission["channels"], name: string, about: string): Permission => ({
  bit: 1n << BigInt(at),
  name,
  about,
  group,
  channels,
});

export const PERMISSIONS: Permission[] = [
  of(0, "General", [], "Administrator", "Everything below, in every channel, private ones too."),
  of(1, "General", [], "Manage community", "Change its name, moderation, bots and where copies of it are kept, and cancel anyone's invite link."),
  of(2, "General", [], "Manage roles", "Change roles below their own, give them to people, and set who can do what in a channel."),
  of(3, "General", [], "Manage channels", "Create, change, order and delete channels, and their webhooks."),
  of(4, "General", [], "View audit log", "See who changed what."),
  of(5, "General", [], "Create invites", "Make links that let people join: ten people a day, or any number with Manage community."),
  of(6, "General", [], "Change own nickname", "Choose the name they go by here."),
  of(7, "General", [], "Manage nicknames", "Change the name others below them go by here."),
  of(8, "General", [], "Remove members", "Take people out. They can come back with an invite."),
  of(9, "General", [], "Ban members", "Take people out and keep them out, and suspend their account on this server, or let them back in."),
  of(10, "General", [], "Time out members", "Keep someone from sending and speaking for a while, and approve new members."),
  of(16, "Text", ["text", "voice"], "View channels", "See a channel at all. The rest needs this."),
  of(17, "Text", ["text"], "Send messages", "Write, reply and react."),
  of(18, "Text", ["text"], "Read message history", "Read what was sent before they could see the channel."),
  of(19, "Text", ["text"], "Attach files", "Send files and pictures."),
  of(21, "Text", ["text"], "Mention @everyone", "Notify everyone at once, or everyone with any role."),
  of(22, "Text", ["text"], "Manage messages", "Delete and pin anyone's messages, and handle reports."),
  of(32, "Voice", ["voice"], "Join calls", "Enter a voice channel and listen."),
  of(33, "Voice", ["voice"], "Speak", "Be heard in a call."),
  of(34, "Voice", ["voice"], "Video", "Turn on their camera in a call."),
  of(35, "Voice", ["voice"], "Share screen", "Show their screen in a call."),
];

/// How high member `id` stands: the place of their highest role, the more
/// the higher, and above all roles for who acts as the owner.
export function rank(community: Community, id: string | undefined): number {
  const m = community.members.find((x) => x.id === id);
  return m ? rankOf(community, m) : -1;
}

/// The same of a member at hand, as where all of them are asked about.
export function rankOf(community: Community, m: Community["members"][number]): number {
  if (m.owner) return Infinity;
  return Math.max(0, ...community.roles.map((r, i) => (m.roles.includes(r.id) ? community.roles.length - i : 0)));
}

/// Whether role `role` is below `height` (a [`rank`]).
export function roleBelow(community: Community, role: number, height: number): boolean {
  const at = community.roles.findIndex((r) => r.id === role);
  return at >= 0 && community.roles.length - at < height;
}
