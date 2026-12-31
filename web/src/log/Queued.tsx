// What ends a message that waits here for something before it goes.

import type { PendingMessage } from "../shared/protocol";
import { slowmodeText } from "../slowmode";
import { useLeftUntil } from "../ui/countdown";

type Waits = NonNullable<PendingMessage["waits"]>;

const listed = (names: string[]) => [names.slice(0, -1).join(", "), names[names.length - 1]].filter(Boolean).join(" and ");

function saidOf({ stuck, files, until }: Waits, left: number, online: boolean): string {
  if (stuck) return `Not sent yet: hidden data can't be removed from ${listed(stuck.map((f) => f.name))}`;
  if (files) {
    if (!online) return "Waiting for a connection to upload its files";
    const part = files.total > 0 ? Math.min(99, Math.floor((100 * files.sent) / files.total)) : 0;
    return `Uploading its files: ${part} %`;
  }
  if (until === undefined) return "Slow mode: goes once your earlier message has gone";
  return left > 0 ? `Slow mode: goes in ${slowmodeText(left)}` : "Going in a moment";
}

export function Queued({
  waits,
  online,
  tabIndex,
  onTakeBack,
  onAsIs,
}: {
  waits: Waits;
  online: boolean;
  tabIndex?: number;
  onTakeBack: () => void;
  /// Sends these of its files as they are: those named here, and no other that
  /// turns out the same since.
  onAsIs: (files: string[]) => void;
}) {
  const left = useLeftUntil(waits.until);
  return (
    <div className="row-end">
      <span className="muted" dir="auto">
        {saidOf(waits, left, online)}
      </span>
      <div className="actions">
        {waits.stuck && (
          <button type="button" tabIndex={tabIndex} onClick={() => onAsIs(waits.stuck!.map((f) => f.id))}>
            {waits.stuck.length === 1 ? "Send as it is" : `Send all ${waits.stuck.length} as they are`}
          </button>
        )}
        <button type="button" tabIndex={tabIndex} title="Puts it back in the message field" onClick={onTakeBack}>
          Take back
        </button>
      </div>
    </div>
  );
}
