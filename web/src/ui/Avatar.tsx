// The one picture of a person, conversation or group, at every size.

import { useProfile } from "../profiles";
import { profiles } from "../session";

/// How many fills there are: --avatar-0 and up in tokens.css.
const FILLS = 9;

/// The fill of `key`, the same everywhere a person is shown. It goes by the
/// address rather than the name, which people change, and two people can
/// share.
export function fillOf(key: string): number {
  let hash = 0;
  for (const ch of key) hash = (hash * 31 + ch.codePointAt(0)!) >>> 0;
  return hash % FILLS;
}

type Size = "small" | "normal" | "large";

/// A person's picture where their profile has one, else their initial.
/// `of` is their address, or for a group its key: give it wherever it is
/// known, so nobody changes colour from one screen to the next. `picture`
/// stands in for the profile's, for one being chosen (null for none).
export function Avatar({ name, of, size = "normal", picture }: { name: string; of?: string; size?: Size; picture?: string | null }) {
  const shown = useProfile(profiles, of);
  const src = picture === undefined ? shown?.picture : picture;
  const className = size === "normal" ? "avatar" : `avatar ${size}`;
  if (src) return <img className={className} src={src} alt="" aria-hidden="true" />;
  return (
    <span className={className} data-fill={fillOf(of ?? name)} aria-hidden="true">
      {[...name.trim()][0]?.toUpperCase() ?? "?"}
    </span>
  );
}
