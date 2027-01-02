// What is asked where this device heard of a change to the account that its
// server has no word of.

import { useState } from "react";
import { client } from "../session";
import { ask } from "../ui/ask";
import { Dialog } from "../ui/Dialog";
import { FormEnd } from "../ui/FormEnd";
import { Notice } from "../ui/Notice";
import { useNotice } from "../notices";
import { Renew } from "../renew";
import { serverName } from "../shared/links";
import type { HomeScreen } from "../shared/protocol";

/// Asks, then does what `request` says, which takes the account from this
/// device.
async function eraseHere(request: Extract<Parameters<typeof client.request>[0], { op: "followRemoval" | "followKeys" }>) {
  const yes = await ask({
    title: "Delete your account from this device?",
    about: "This device is signed out, and everything it kept is deleted.",
    act: "Delete",
  });
  if (yes) await client.request(request);
}

/// What this device knows of a change to the account that its person may
/// not have made, and the way back, which stays open once there is nothing
/// left to say.
export function HeardNotices({ home }: { home: HomeScreen | null }) {
  const [refusing, setRefusing] = useState(false);
  const [notMyKeys, setNotMyKeys] = useState(false);
  const refuse = () => setRefusing(true);
  const here = serverName(location.host);
  // No signed-in device told this device's server of it, so whoever holds a copy
  // of the account's key could have made it up.
  useNotice(
    home?.heardRemoval && {
      id: "keys-heard:removal",
      level: "act",
      name: "Did you remove this device?",
      text: (
        <>
          <strong>Did you remove this device from your account?</strong>{" "}
          Your server knows nothing of it. Nothing was deleted here. If it wasn't you, someone else has your account's
          keys.
        </>
      ),
      actions: [
        { label: "I removed it", run: () => eraseHere({ op: "followRemoval" }) },
        { label: "I didn't remove it", run: refuse },
      ],
    },
  );
  // New keys that a log holds, signed with the recovery key, and that no home
  // has from a signed-in device.
  useNotice(
    home?.heardKeys && {
      id: "keys-heard",
      level: "act",
      name: "Did you change your keys?",
      text: (
        <>
          {notMyKeys ? (
            "Then someone else has your recovery key. Keep this device as it is, and make a new recovery key under Settings › Privacy and security."
          ) : (
            <>
              Something signed with your recovery key says your account's keys were changed, but your server, {here}, knows
              nothing of it. Nothing was deleted here. <strong>Did you change them?</strong>
            </>
          )}
        </>
      ),
      actions: [
        ...(notMyKeys ? [] : [{ label: "I didn't change them", run: () => setNotMyKeys(true) }]),
        { label: "I changed them: delete everything on this device…", run: () => eraseHere({ op: "followKeys" }) },
      ],
    },
  );
  return refusing && home && <Refuse home={home} onClose={() => setRefusing(false)} />;
}

/// Takes back a change its person didn't make, then has the account renewed,
/// without which whoever made it can do it again.
function Refuse({ home, onClose }: { home: HomeScreen; onClose: () => void }) {
  const [stage, setStage] = useState<"ask" | "working" | "kept" | "renew">("ask");
  const [error, setError] = useState<string | null>(null);
  async function keep() {
    setStage("working");
    setError(null);
    try {
      await client.request({ op: "refuseRemoval" });
      setStage("kept");
    } catch (e) {
      setError((e as Error).message);
      setStage("ask");
    }
  }
  if (stage === "renew") return <Renew why="stranger" home={home} onClose={onClose} />;
  if (stage === "kept") {
    return (
      <Dialog key="kept" title="Your account stays" onClose={onClose}>
        <div className="stack">
          <p role="status">
            Nothing changed. Now set a new password, and take off every device that isn't yours: whoever did this may have one
            of them. A device that isn't signed in keeps its messages, and asks.
          </p>
          <FormEnd action="Set a new password…" onAction={() => setStage("renew")} cancel="Later" onCancel={onClose} />
        </div>
      </Dialog>
    );
  }
  return (
    <Dialog key="ask" title="Keep your account here" onClose={onClose}>
      <div className="stack">
        <p>
          Your account keeps the devices it had. If you did make the change yourself, close this
          instead.
        </p>
        {error && <Notice kind="error">{error}</Notice>}
        <FormEnd
          action="Keep it here"
          busy={stage === "working" && "Keeping it…"}
          onAction={() => void keep()}
          onCancel={onClose}
        />
      </div>
    </Dialog>
  );
}
