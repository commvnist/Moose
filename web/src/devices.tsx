// The account's devices and signing a new one in: the list in the settings,
// removing one, and linking a device with the code it shows.

import { useEffect, useState, type FormEvent } from "react";
import { WorkerError } from "./client";
import { date, onDay, sentence, time, when } from "./shared/dates";
import { ScanQrCodeIcon, TrashIcon } from "./icons/index";
import { Setting } from "./ui/Setting";
import { OpenElsewhere } from "./OpenElsewhere";
import { APP } from "./shared/name";
import { claimedName } from "./shared/names";
import type { HomeScreen, Screen, SignedIn } from "./shared/protocol";
import { client } from "./session";
import { platform } from "./platform";
import { ask } from "./ui/ask";
import { Dialog } from "./ui/Dialog";
import { FormEnd } from "./ui/FormEnd";
import { Notice, quietly } from "./ui/Notice";
import { canScan, Scanner } from "./ui/Scanner";
import { keyHere } from "./recovery";
import { useListsHere } from "./ui/listsHere";
import { useRun } from "./settingsState";
import { RemoveEarlier } from "./removeEarlier";
import { RemoveDevice } from "./RemoveDevice";
import { SignOut } from "./SignIn";

// -- Devices --------------------------------------------------------------------

export function Devices({ home, screen }: { home: HomeScreen; screen: Screen }) {
  const [leaving, setLeaving] = useState(false);
  const [linking, setLinking] = useState(false);
  const [removing, setRemoving] = useState<{ device: string; name: string; erases: boolean } | null>(null);
  /// The earlier device already off the account and to be erased.
  const [earlier, setEarlier] = useState<{ device: string; name: string } | null>(null);
  const { busy, error, run } = useRun();
  const [signIns, setSignIns] = useState<SignedIn[] | null>(null);
  const read = () => client.request<SignedIn[] | null>({ op: "signIns" }).then(setSignIns);
  // Again whenever the account's devices change or a sign-in is told, and
  // while this is open: a device shows its key a moment after it signs in.
  const listed = home.devices.map((d) => d.device).join();
  useEffect(() => {
    // Out of reach, the list below stands without them.
    const again = () => void read().catch((e: unknown) => console.warn("moose: where the account is signed in wasn't read:", e));
    again();
    const timer = setInterval(again, 10_000);
    return () => clearInterval(timer);
  }, [listed, home.newSignIns?.at]);
  /// The last use of a device's sign-ins, for one that has any.
  const lastUsed = (device: string) => {
    const used = (signIns ?? []).filter((s) => s.device === device).map((s) => s.used);
    return used.length > 0 ? ` · Last used ${onDay(Math.max(...used))}` : "";
  };
  const others = (signIns ?? []).filter((s) => s.device === null && !s.current);
  return (
    <>
      <ul className="people" aria-label="Your devices">
        {home.devices.map((d) => (
          <li key={d.device}>
            <span className="who">
              <strong>{claimedName(d.label) || "Unnamed device"}</strong>
              <small className="muted">
                Added {date(d.issuedAt)}
                {d.current ? " · This device" : lastUsed(d.device)}
              </small>
            </span>
            {d.current && (
              <button type="button" aria-label="Sign out of this device…" onClick={() => setLeaving(true)}>
                Sign out…
              </button>
            )}
            {!d.current && (
              <button
                className="icon-button small"
                aria-label={`Remove ${claimedName(d.label) || "Unnamed device"}`}
                title="Remove device"
                disabled={busy}
                onClick={async () => {
                  const name = claimedName(d.label) || "Unnamed device";
                  const erases = await client.request<boolean>({ op: "removalErases", device: d.device }).catch(() => true);
                  setRemoving({ device: d.device, name, erases });
                }}
              >
                <TrashIcon size={16} />
              </button>
            )}
          </li>
        ))}
        {home.signedOut.map((d) => (
          <li key={d.device}>
            <span className="who">
              <strong>{d.label || "Unnamed device"}</strong>
              <small className="muted">Signed out. It may still hold messages.</small>
            </span>
            <button
              className="small"
              aria-label={`Erase it: ${d.label || "Unnamed device"}`}
              disabled={busy}
              onClick={async () => {
                const yes = await ask({
                  title: `Erase ${d.label || "Unnamed device"}?`,
                  about:
                    "This device was signed out but not told to delete its messages. If it's yours and you didn't sign it out, someone has your account's keys: keep it, and change your keys.",
                  act: "Erase",
                });
                if (!yes) return;
                const erases = await client.request<boolean>({ op: "removalErases", device: d.device }).catch(() => true);
                if (erases) void run(() => client.request({ op: "eraseOther", device: d.device }));
                else setEarlier({ device: d.device, name: d.label || "Unnamed device" });
              }}
            >
              Erase it
            </button>
          </li>
        ))}
      </ul>
      {others.length > 0 && (
        <>
          <h3>Other sign-ins</h3>
          <p className="muted">
            These haven't shown that they are one of the devices above. An app that wasn't updated yet doesn't. If you
            don't know one, change your keys below: ending it here only signs it out.
          </p>
          <ul className="people" aria-label="Other sign-ins">
            {others.map((s) => (
              <li key={s.id}>
                <span className="who">
                  <strong>{s.claims === null ? "Unknown device" : `Says it is ${s.claims || "an unnamed device"}`}</strong>
                  <small className="muted">
                    Signed in {time(s.created)} · Last used {onDay(s.used)}
                  </small>
                </span>
                <button
                  className="small"
                  aria-label={`End the sign-in of ${time(s.created)}`}
                  disabled={busy}
                  onClick={() =>
                    void run(async () => {
                      await client.request({ op: "endSignIn", id: s.id });
                      await read();
                    })
                  }
                >
                  End
                </button>
              </li>
            ))}
          </ul>
        </>
      )}
      {error && <Notice kind="error">{error}</Notice>}
      {home.listsChangedAt !== null && (
        <p className="muted">{sentence(`Your saved lists last changed ${when(home.listsChangedAt / 1000)}`)}</p>
      )}
      {home.lacking && (
        <Setting
          name="Some saved lists aren't complete"
          about={`Your server doesn't have the newest copy of: ${home.lacking.names}. Open Moose on your other devices: one that has it brings it back by itself. If none does, go on with what's here.`}
        >
          <button type="button" disabled={busy} onClick={() => void run(() => useListsHere(home.lacking!))}>
            Use what this device has…
          </button>
        </Setting>
      )}
      <OpenElsewhere />
      <Setting
        name="Link a device"
        about={`On the new device, open ${location.host} in a browser, or type it in the app. Then choose "Use a signed-in device".`}
      >
        <button type="button" aria-label="Link a device…" onClick={() => setLinking(true)}>
          Link…
        </button>
      </Setting>
      {linking && <LinkDevice onClose={() => setLinking(false)} />}
      {removing && <RemoveDevice {...removing} home={home} keyHere={keyHere(screen)} onClose={() => setRemoving(null)} />}
      {earlier && <RemoveEarlier {...earlier} off onClose={() => setEarlier(null)} />}
      {leaving && <SignOut home={home} screen={screen} onClose={() => setLeaving(false)} />}
    </>
  );
}

/// Adds a new device to this account from the link it shows under "Use a
/// signed-in device", once the code it shows is typed here.
export function LinkDevice({ link, onClose }: { link?: string; onClose: () => void }) {
  const [text, setText] = useState(link ?? "");
  const [address, setAddress] = useState<string | null>(null);
  const [code, setCode] = useState("");
  const [stage, setStage] = useState<"form" | "working" | "done" | "ended">("form");
  const [error, setError] = useState<string | null>(null);
  const [scanning, setScanning] = useState(false);

  async function open(from: string) {
    setError(null);
    setStage("working");
    try {
      const accepted = await client.request<{ address: string }>({ op: "linkAccept", link: from });
      setAddress(accepted.address);
      setStage("form");
    } catch (e) {
      setError((e as Error).message);
      setStage("form");
    }
  }
  useEffect(() => {
    // Opened on the next turn, so a mount that is undone at once (as React's
    // development checks do) opens nothing.
    const opening = link ? setTimeout(() => void open(link), 0) : undefined;
    return () => {
      clearTimeout(opening);
      quietly(client.request({ op: "linkCancel" }));
    };
    // Opens the link it was given once; the dialog's own form does the rest.
  }, []);

  async function confirmCode(event: FormEvent) {
    event.preventDefault();
    setError(null);
    setStage("working");
    try {
      await client.request({ op: "linkConfirm", code });
      setStage("done");
    } catch (e) {
      setError((e as Error).message);
      setCode("");
      setStage(e instanceof WorkerError && e.code === "LINK_ENDED" ? "ended" : "form");
    }
  }

  const busy = stage === "working";
  return (
    <Dialog title="Link a device" onClose={onClose}>
      {stage === "done" ? (
        <>
          <p role="status">Now press Sign in on the new device.</p>
          <FormEnd action="Done" onAction={onClose} />
        </>
      ) : stage === "ended" ? (
        <>
          <Notice kind="error">{error}</Notice>
          <FormEnd action="Done" onAction={onClose} />
        </>
      ) : address === null ? (
        <form
          className="stack"
          onSubmit={(e) => {
            e.preventDefault();
            void open(text);
          }}
        >
          <p className="muted">
            On the new device, open {location.host} in a browser, or type it in the app. Choose "Use a signed-in device" there,
            then {platform.inPhoneApp && canScan() ? "scan the code it shows, or paste its link here." : "paste the link it shows here."} If
            your server is private, the new device needs its link first: see "Open on another device".
          </p>
          {platform.inPhoneApp && canScan() && (
            <button type="button" disabled={busy} onClick={() => setScanning(!scanning)}>
              {!scanning && <ScanQrCodeIcon size={16} />}
              {scanning ? "Stop scanning" : "Scan the code"}
            </button>
          )}
          {scanning && (
            <Scanner
              label="Camera, looking for the new device's code"
              instead="paste the link"
              onCode={(found) => {
                setScanning(false);
                setText(found);
                void open(found);
              }}
              onError={(message) => {
                setScanning(false);
                setError(message);
              }}
            />
          )}
          <label>
            <span>Link from the new device</span>
            <input value={text} onChange={(e) => setText(e.target.value)} disabled={busy} autoFocus data-autofocus />
          </label>
          {error && (
            <Notice kind="error">{error}</Notice>
          )}
          <FormEnd action="Continue" busy={busy && "Opening…"} disabled={!text.trim()} onCancel={onClose} />
        </form>
      ) : (
        <form className="stack" onSubmit={confirmCode}>
          <p className="link-warning" role="note">
            <strong>Only continue if the new device is in front of you.</strong> It will be signed in as {address},
            with your conversations and friends. Never type a code that someone sends or reads to you.
          </p>
          <label>
            <span>Code shown on the new device</span>
            <input
              value={code}
              onChange={(e) => setCode(e.target.value.replace(/\D/g, "").slice(0, 6))}
              inputMode="numeric"
              autoComplete="one-time-code"
              disabled={busy}
              autoFocus data-autofocus
            />
            <small className="muted">6 digits. If it doesn't work, update {APP} on the other device first.</small>
          </label>
          {error && (
            <Notice kind="error">{error}</Notice>
          )}
          <FormEnd action="Link device" busy={busy && "Linking…"} disabled={code.length !== 6} onCancel={onClose} />
        </form>
      )}
    </Dialog>
  );
}
