// The one picture of a person, conversation or group, at every size.

import { useProfile } from "../profileStore";
import { profiles } from "../session";
import type { Choice } from "../shared/status";
import { StatusMark } from "./StatusMark";

/// How many fills there are: --avatar-0 and up in tokens.css.
const FILLS = 9;

/// The fill of `key`, the same everywhere a person is shown. It goes by their
/// account rather than the name, which people change, and two people can
/// share.
export function fillOf(key: string): number {
  let hash = 0;
  for (const ch of key) hash = (hash * 31 + ch.codePointAt(0)!) >>> 0;
  return hash % FILLS;
}

type Size = "small" | "normal" | "large";

/// A person's picture where their profile has one, else their initial.
/// `of` is their account, hex, or for a group its key: give it wherever it is
/// known, so nobody changes colour from one screen to the next. `picture`
/// stands in for the profile's, for one being chosen (null for none). `mark`
/// is their state, where it is shown and known.
export function Avatar({
  name,
  of,
  size = "normal",
  picture,
  mark,
}: {
  name: string;
  of?: string;
  size?: Size;
  picture?: string | null;
  mark?: Choice | null;
}) {
  const shown = useProfile(profiles, of);
  const src = picture === undefined ? shown?.picture : picture;
  const className = size === "normal" ? "avatar" : `avatar ${size}`;
  const drawn = src ? (
    <img className={className} src={src} alt="" aria-hidden="true" />
  ) : (
    <span className={className} data-fill={fillOf(of ?? name)} aria-hidden="true">
      {[...name.trim()][0]?.toUpperCase() ?? "?"}
    </span>
  );
  if (!mark) return drawn;
  return (
    <span className="marked">
      {drawn}
      <StatusMark state={mark} />
    </span>
  );
}
