// The way on where the messages kept on this device are damaged: the person
// has them made anew, with what can still be read of them.

import { useState } from "react";
import type { Screen } from "./shared/protocol";
import { client } from "./session";
import { useRun } from "./settingsState";
import { Dialog } from "./ui/Dialog";
import { FormEnd } from "./ui/FormEnd";
import { Notice } from "./ui/Notice";

const AFTER = "Those your server still has come back as you open each channel.";

export function RepairMessages({ of, onClose }: { of: NonNullable<Screen["repairable"]>; onClose: () => void }) {
  const { busy, error, run } = useRun();
  /// How many were saved; null where nothing was damaged after all.
  const [done, setDone] = useState<{ saved: number | null } | null>(null);
  // As it was asked: what the notice says changes meanwhile.
  const [found] = useState(of);
  if (done) {
    const { saved } = done;
    // Moose reads the messages anew as it starts.
    const again = () => location.reload();
    return (
      <Dialog title={saved === null ? "Nothing was deleted" : "Repaired"} onClose={again}>
        <p role="status">
          {saved === null
            ? "All messages kept on this device can be read again."
            : saved === 0
              ? `None of the old messages could be read. ${AFTER}`
              : `${saved === 1 ? "1 message was" : `${saved.toLocaleString("en")} messages were`} saved. ${AFTER}`}
        </p>
        <FormEnd action="Done" onAction={again} />
      </Dialog>
    );
  }
  return (
    <Dialog title="Repair the messages kept here?" onClose={() => busy || onClose()}>
      {found === "torn" ? (
        <p>
          Moose can&apos;t read all the messages this device keeps. Repairing saves those that can still be read and deletes
          the rest from this device for good.
        </p>
      ) : (
        <p>
          Moose can&apos;t open the messages this device keeps, so none of them can be saved. Repairing deletes them from this
          device for good.
        </p>
      )}
      <p>
        Messages your server still has come back. Those it no longer has don&apos;t. Your account and communities stay as they
        are. First close Moose everywhere else on this device. It starts again at the end, which stops any upload.
      </p>
      {busy && <p role="status">Keep Moose open until this is done.</p>}
      {error && <Notice kind="error">{error}</Notice>}
      <FormEnd
        action="Repair"
        danger
        busy={busy && "Repairing…"}
        onAction={() => void run(async () => setDone({ saved: (await client.request({ op: "repairMessages" })) as number | null }))}
        onCancel={onClose}
      />
    </Dialog>
  );
}
