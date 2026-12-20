// What each permission is called and what it lets someone do. The engine's
// own names are in the order of their bits and say "server" for a community.

// Permission bits; their positions are fixed by the signed log's format.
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
} as const;
const WORDS = new Map<bigint, [name: string, about: string]>([
  [P.administrator, ["Administrator", "Everything below, in every channel."]],
  [P.manageServer, ["Manage community", "Change its name, moderation, bots and where copies of it are kept."]],
  [P.manageRoles, ["Manage roles", "Change roles below their own, give them to people, and set who can do what in a channel."]],
  [P.manageChannels, ["Manage channels", "Create, change, order and delete channels, and their webhooks."]],
  [P.viewAuditLog, ["View audit log", "See who changed what."]],
  [P.createInvite, ["Create invites", "Make links that let people join."]],
  [P.changeNickname, ["Change own nickname", "Choose the name they go by here."]],
  [P.manageNicknames, ["Manage nicknames", "Change the name others go by here."]],
  [P.kickMembers, ["Remove members", "Take people out. They can come back with an invite."]],
  [P.banMembers, ["Ban members", "Take people out and keep them out, or let them back in."]],
  [P.timeoutMembers, ["Time out members", "Keep someone from sending and speaking for a while, and approve new members."]],
  [P.viewChannel, ["View channels", "See a channel at all. The rest needs this."]],
  [P.sendMessages, ["Send messages", "Write, reply and react."]],
  [P.readMessageHistory, ["Read message history", "Read what was sent before they could see the channel."]],
  [1n << 19n, ["Attach files", "Send files and pictures."]],
  [1n << 20n, ["Embed links", ""]],
  [1n << 21n, ["Mention @everyone", "Notify everyone at once, or everyone with any role."]],
  [1n << 22n, ["Manage messages", "Delete and pin anyone's messages, and handle reports."]],
  [1n << 32n, ["Join calls", "Enter a voice channel and listen."]],
  [1n << 33n, ["Speak", "Be heard in a call."]],
  [1n << 34n, ["Video", "Turn on their camera in a call."]],
  [1n << 35n, ["Share screen", "Show their screen in a call."]],
  [1n << 36n, ["Mute members", ""]],
  [1n << 37n, ["Deafen members", ""]],
  [1n << 38n, ["Move members", ""]],
  [1n << 39n, ["Priority speaker", ""]],
]);

/// One this app doesn't know yet keeps the engine's name.
export function permissionWords({ value, name }: { value: number; name: string }): { name: string; about: string } {
  const [known, about] = WORDS.get(BigInt(value)) ?? [name, ""];
  return { name: known, about };
}
