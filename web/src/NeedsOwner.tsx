// Tells another administrator of the account's own server that only its owner
// can mend what has been wrong with its machine for a week. What it is, is the
// owner's to know.

import { claimedName } from "./shared/names";
import { useNotice } from "./notices";
import type { HomeScreen } from "./shared/protocol";

const WEEK_MS = 7 * 86_400_000;

export function NeedsOwner({ home }: { home: HomeScreen | null }) {
  const needs = home?.needsOwner;
  useNotice(
    needs && {
      id: "server-needs-owner",
      level: "ask",
      name: "Your server needs its owner",
      text: `Your server has needed its owner for a week. Tell ${claimedName(needs.owner) || "its owner"} to look at Moose.`,
      actions: [],
      later: () => WEEK_MS,
    },
  );
  return null;
}
