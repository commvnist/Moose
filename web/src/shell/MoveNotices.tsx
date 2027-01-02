// What is said after an account or its keys moved.

import { useState, type FormEvent } from "react";
import { appServers } from "../appServers";
import { client } from "../session";
import { ask } from "../ui/ask";
import { Dialog } from "../ui/Dialog";
import { FormEnd } from "../ui/FormEnd";
import { Notice } from "../ui/Notice";
import { useNotice } from "../notices";
import { Renew } from "../renew";
import { useRun } from "../settingsState";
import { useWayIn } from "../WayIn";
import { serverName } from "../shared/links";
import type { HomeScreen } from "../shared/protocol";

const signInThere = async (host: string, closed: () => void, again: boolean) => {
  const { link, needsDoor } = await client.request<{ link: string; needsDoor: boolean }>({ op: "linkTo", host, path: "/" });
  // In the apps the person goes there from the first page, where the link of
  // a private server can be pasted too.
  if (needsDoor && !(appServers && again)) closed();
  else if (appServers) appServers.show(needsDoor ? "" : link);
  else location.assign(link);
};

/// Asks, then does what `request` says, which takes the account from this
/// device.
async function eraseHere(request: Extract<Parameters<typeof client.request>[0], { op: "followMove" | "followKeys" }>) {
  const yes = await ask({
    title: "Delete your account from this device?",
    about: "This device is signed out, and everything it kept is deleted.",
    act: "Delete",
  });
  if (yes) await client.request(request);
}

/// Has the home the account left take word of the move, which it does only
/// from someone with a way into the account.
function TellHome({ moved, onClose }: { moved: NonNullable<HomeScreen["moved"]>; onClose: () => void }) {
  const here = serverName(location.host);
  const way = useWayIn();
  const { busy, error, run } = useRun();
  const tell = (event: FormEvent) => {
    event.preventDefault();
    void run(async () => {
      if (!(await client.request<boolean>({ op: "moveAllow", host: moved.host, way: way.way() }))) {
        throw new Error(`${here} doesn't answer. Try again later.`);
      }
      onClose();
    });
  };
  return (
    <Dialog title={`Tell ${here} that you moved`} onClose={onClose}>
      <form className="stack" onSubmit={tell}>
        <p>It then sends people to {moved.address}, and your other devices follow. It asks for your sign-in there to know that it's you.</p>
        {way.fields(busy)}
        {error && <Notice kind="error">{error}</Notice>}
        <FormEnd action="Tell it" busy={busy && "Telling it…"} disabled={!way.ready} onCancel={onClose} />
      </form>
    </Dialog>
  );
}

/// What this device knows of a change to the account that its person may
/// not have made, and the way back, which stays open once there is nothing
/// left to say. Whoever didn't move it can take it back.
export function MoveNotices({ home }: { home: HomeScreen | null }) {
  const [refusing, setRefusing] = useState(false);
  /// The private server moved to, whose link this device lacks.
  const [closed, setClosed] = useState<string | null>(null);
  const [notMyKeys, setNotMyKeys] = useState(false);
  const refuse = () => setRefusing(true);
  const { moved, heardMove: heard } = home ?? {};
  const here = serverName(location.host);
  useNotice(
    moved && {
      id: "moved",
      level: "act",
      name: "Your account moved",
      text: (
        <>
          Your account moved to {moved.address}. Sign in there to go on with it: here it only shows what this device has,
          and sends nothing to {here}.
          {moved.untold && " That server doesn't know yet, and still gives people your old address."}
          {closed === moved.host && (
            <>
              {" "}
              {serverName(moved.host)} is private, and this device doesn't have its link. A device signed in there shows it
              in Settings. {appServers ? "Copy that link, press the button again, and paste it on the next page." : "Open that link here."}
            </>
          )}
        </>
      ),
      actions: [
        { label: "Sign in there", run: () => signInThere(moved.host, () => setClosed(moved.host), closed === moved.host) },
        ...(moved.untold ? [{ label: "Tell it…", dialog: (close: () => void) => <TellHome moved={moved} onClose={close} /> }] : []),
        { label: "I didn't move it", run: refuse },
      ],
    },
  );
  // No signed-in device told this device's home of such a move, so whoever
  // holds a copy of the account's key could have made it up.
  const to = heard && !heard.removed ? heard.address : null;
  useNotice(
    !!to && {
      id: "keys-heard:move",
      level: "act",
      name: "Did you move your account?",
      text: (
        <>
          <strong>Did you move your account to {to}?</strong> Your server knows nothing of it.{" "}
          Nothing has changed on this device. If it wasn't you, someone else has your account's keys.
        </>
      ),
      actions: [
        { label: "I moved it", run: () => client.request({ op: "followMove", address: to, removed: false }) },
        { label: "I didn't move it", run: refuse },
      ],
    },
  );
  useNotice(
    heard?.removed && {
      id: "keys-heard:removal",
      level: "act",
      name: "Did you remove this device?",
      text: (
        <>
          <strong>Did you remove this device from your account{heard.address && ` and move the account to ${heard.address}`}?</strong>{" "}
          Your server knows nothing of it. Nothing was deleted here. If it wasn't you, someone else has your account's
          keys.
        </>
      ),
      actions: [
        { label: "I removed it", run: () => eraseHere({ op: "followMove", address: heard.address, removed: true }) },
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
  return refusing && home && <RefuseMove home={home} onClose={() => setRefusing(false)} />;
}

/// Takes the account back from a move its person didn't make, then has it
/// renewed, without which whoever made it can do it again.
function RefuseMove({ home, onClose }: { home: HomeScreen; onClose: () => void }) {
  const [stage, setStage] = useState<"ask" | "working" | "kept" | "renew">("ask");
  const [error, setError] = useState<string | null>(null);
  async function keep() {
    setStage("working");
    setError(null);
    try {
      await client.request({ op: "refuseMove" });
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
            Your old address is yours again. Now set a new password, and take off every device that isn't yours: whoever did this may have one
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
          Your account keeps the address and the devices it had. If you did make the change yourself, close this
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
