// What a message may hold, said beside its field where it holds more: none of
// it is cut off unsaid.

import { MAX_LENGTH } from "../shared/protocol";
import { Notice } from "../ui/Notice";

/// How many characters `text` is over what one message takes.
export const tooLong = (text: string) => Math.max(0, text.trim().length - MAX_LENGTH);

export function TooLong({ by }: { by: number }) {
  if (by === 0) return null;
  const said = by.toLocaleString("en");
  return (
    <Notice kind="warning">
      {by === 1 ? "This is 1 character too long" : `This is ${said} characters too long`}: one message takes {MAX_LENGTH.toLocaleString("en")}. Shorten it, or send it in parts.
    </Notice>
  );
}
