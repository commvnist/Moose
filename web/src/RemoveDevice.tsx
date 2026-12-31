// Removing a device from the account. A device the person still has only
// needs signing out; one they don't have knows the account's keys.

import { useEffect, useState } from "react";
import { client } from "./session";
import type { HomeScreen, SignedIn } from "./shared/protocol";
import { claimedName } from "./shared/names";
import { RemoveEarlier } from "./removeEarlier";
import { useRun } from "./settingsState";
import { ShutOut } from "./ShutOut";
import { Dialog } from "./ui/Dialog";
import { Notice } from "./ui/Notice";
import { Words } from "./ui/FormEnd";

/// `erases`: it deletes what it kept once removed, as one that was added
/// after this device.
export function RemoveDevice({
  device,
  name,
  erases,
  home,
  keyHere,
  onClose,
}: {
  device: string;
  name: string;
  erases: boolean;
  home: HomeScreen;
  keyHere: boolean;
  onClose: () => void;
}) {
  const [step, setStep] = useState<"ask" | "earlier" | "lost">("ask");
  const [has, setHas] = useState(true);
  /// The devices it signed in, which whoever had it may hold.
  const [linked, setLinked] = useState<{ device: string; name: string }[]>([]);
  const [withLinked, setWithLinked] = useState(false);
  const { busy, error, run } = useRun();
  useEffect(() => {
    client.request<SignedIn[] | null>({ op: "signIns" }).then(
      (all) => {
        const its = new Set((all ?? []).filter((s) => s.linkedBy === device && !s.current).map((s) => s.device));
        setLinked(home.devices.filter((d) => its.has(d.device)).map((d) => ({ device: d.device, name: claimedName(d.label) || "A device with no name" })));
      },
      (e: unknown) => console.warn("moose: the devices it signed in aren't known:", e),
    );
  }, []);
  const also = async () => {
    if (withLinked) for (const one of linked) await client.request({ op: "removeDevice", device: one.device });
  };
  if (step === "earlier") return <RemoveEarlier device={device} name={name} off={false} first={also} onClose={onClose} />;
  if (step === "lost") return <ShutOut lost={name} erases={erases} home={home} keyHere={keyHere} onClose={onClose} />;
  const remove = (still: boolean) => {
    setHas(still);
    void run(async () => {
      await also();
      await client.request({ op: "removeDevice", device });
      if (still) onClose();
      else setStep("lost");
    });
  };
  return (
    <Dialog title={`Remove ${name} from your account?`} onClose={onClose}>
      <div className="stack">
        <p>{erases ? "It's signed out everywhere and deletes what it kept." : "It's signed out everywhere."} Do you still have it?</p>
        {linked.length > 0 && (
          <label className="toggle">
            <input type="checkbox" checked={withLinked} onChange={(e) => setWithLinked(e.target.checked)} disabled={busy} />
            <span>Also remove what it signed in: {linked.map((d) => d.name).join(", ")}</span>
          </label>
        )}
        {error && <Notice kind="error">{error}</Notice>}
        <div className="actions">
          <button type="button" disabled={busy} onClick={() => (erases ? remove(true) : setStep("earlier"))}>
            <Words busy={busy && has && "Removing…"}>Yes, remove it</Words>
          </button>
          <button type="button" className="primary danger" disabled={busy} onClick={() => remove(false)}>
            <Words busy={busy && !has && "Removing…"}>No, it's gone</Words>
          </button>
        </div>
      </div>
    </Dialog>
  );
}
