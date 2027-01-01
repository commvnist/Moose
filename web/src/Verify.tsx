// Checking that a contact's identity key is really theirs: a safety number
// both people see the same, and a QR code either can scan from the other's
// screen. A server that answered a lookup with a key of its own would show
// a different number on each side.

import { useEffect, useState } from "react";
import { APP } from "./shared/name";
import { Client } from "./client";
import { Setting } from "./ui/Setting";
import { Dialog } from "./ui/Dialog";
import { ScanQrCodeIcon, ShieldCheckIcon } from "./icons/index";
import type { Contacts, KeyChange } from "./shared/protocol";
import { FormEnd } from "./ui/FormEnd";
import { Notice, orSay } from "./ui/Notice";
import { canScan, Scanner } from "./ui/Scanner";

/// A small mark beside the name of someone this account verified.
export function VerifiedBadge({ identity, contacts }: { identity: string; contacts: Contacts }) {
  if (!contacts.verified.includes(identity)) return null;
  return (
    <span className="verified" title="Verified">
      <ShieldCheckIcon size={16} />
      <span className="visually-hidden">, verified</span>
    </span>
  );
}

/// The notice that `change.name`'s key changed, with the one click that
/// acknowledges it.
export function KeyChangeNotice({ client, change }: { client: Client; change: KeyChange }) {
  return (
    <Notice
      kind="warning"
      action={
        <button type="button" onClick={() => orSay(client.request({ op: "keyChangeSeen", identity: change.identity }))}>
          {change.hold ? "Continue" : "Done"}
        </button>
      }
    >
      {change.name}'s safety number changed. This happens when they change their keys, or when someone else is trying to
      pose as them.{" "}
      {change.hold
        ? `${change.verified ? `You verified ${change.name} before, so sending` : "Sending"} is paused. Check the new number with them, or continue.`
        : `Check it with them if it matters.`}
    </Notice>
  );
}

const RESULTS = {
  matches: (name: string) => `The codes match. ${name} is verified.`,
  differs: (name: string) =>
    `This code doesn't match. It may not be ${name}'s code, or someone may be in between you. Don't mark ${name} as verified.`,
  unreadable: () => `That isn't a ${APP} verification code. Try again.`,
};

/// Shows the safety number and this side's QR code for the person with
/// hex identity key `identity`, scans theirs where the browser can, and
/// marks them verified or not. Begun anew where their key changes meanwhile:
/// what was compared or scanned says nothing of the new one.
export function VerifyDialog(props: Parameters<typeof Verifying>[0]) {
  return <Verifying key={props.identity} {...props} />;
}

function Verifying({
  client,
  identity,
  name,
  contacts,
  onClose,
}: {
  client: Client;
  identity: string;
  name: string;
  contacts: Contacts;
  onClose: () => void;
}) {
  const [shown, setShown] = useState<{ number: string; qr: string } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [result, setResult] = useState<keyof typeof RESULTS | null>(null);
  const [scanning, setScanning] = useState(false);
  const verified = contacts.verified.includes(identity);

  useEffect(() => {
    client
      .request<{ number: string; qr: string }>({ op: "contactCheck", identity })
      .then(setShown, (e: unknown) => setError(e instanceof Error ? e.message : String(e)));
  }, [client, identity]);

  async function act(run: () => Promise<unknown>) {
    setError(null);
    try {
      await run();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }

  async function scanned(code: string) {
    setScanning(false);
    await act(async () => {
      const found = await client.request<keyof typeof RESULTS>({ op: "checkContactCode", identity, code });
      setResult(found);
    });
  }

  const groups = shown?.number.split(" ") ?? [];
  return (
    <Dialog title={`Verify ${name}`} onClose={onClose}>
      <div className="stack verify">
        <p>
          Make sure you're talking to the real {name}. Compare this number with the one {name} sees, in person or on a
          call, or scan each other's code.
        </p>
        {shown ? (
          <>
            <p className="safety-number">
              <span className="visually-hidden">Safety number: </span>
              {[0, 4, 8].map((i) => (
                <span key={i}>{groups.slice(i, i + 4).join(" ")} </span>
              ))}
            </p>
            <img
              className="qr"
              src={`data:image/svg+xml;charset=utf-8,${encodeURIComponent(shown.qr)}`}
              alt={`Your code, for ${name} to scan`}
            />
          </>
        ) : (
          !error && <p className="muted">Loading…</p>
        )}
        {scanning && (
          <Scanner
            label="Camera, looking for their code"
            instead="compare the numbers"
            onCode={(code) => void scanned(code)}
            onError={(m) => {
              setScanning(false);
              setError(m);
            }}
          />
        )}
        {result && <p role="status">{RESULTS[result](name)}</p>}
        {error && (
          <Notice kind="error">{error}</Notice>
        )}
        {canScan() && (
          <Setting name={`${name}'s code`} about="This device's camera compares it for you.">
            <button
              type="button"
              disabled={!shown}
              onClick={() => {
                setResult(null);
                setScanning(!scanning);
              }}
            >
              {!scanning && <ScanQrCodeIcon size={16} />}
              {scanning ? "Stop scanning" : "Scan their code"}
            </button>
          </Setting>
        )}
        {verified && (
          <Setting name="Verified" about={`You verified ${name}.`}>
            <button
              type="button"
              aria-label="Clear verification"
              onClick={() => void act(() => client.request({ op: "setVerified", identity, verified: false }))}
            >
              Clear
            </button>
          </Setting>
        )}
        {verified ? (
          <FormEnd action="Done" onAction={onClose} />
        ) : (
          <FormEnd
            action="Mark as verified"
            disabled={!shown || result === "differs"}
            onAction={() => void act(() => client.request({ op: "setVerified", identity, verified: true }))}
            onCancel={onClose}
          />
        )}
      </div>
    </Dialog>
  );
}
