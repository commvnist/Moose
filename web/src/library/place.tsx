// What the parts of a library's pages share.

import type { Client } from "../client";
import type { Item, Publication, Version } from "../shared/library";

/// What a library's pages need of where they are.
export interface LibraryPlace {
  client: Client;
  channel: number;
  me: string;
  online: boolean;
  /// The channel's key is here, so it can be read and written.
  ready: boolean;
  /// What is being published from this tab.
  running: Publication[];
  nameOf: (member: string) => string;
}

export const HIDDEN = (rule: string) => `Hidden from members by this server's rule "${rule}".`;

/// The words for a version's place among the others.
export const versionName = (item: Item, v: Version) => (item.kind === "document" ? `Version ${v.number}` : v.name || "Unnamed");
