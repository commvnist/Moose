// Checking that a contact's identity key is really theirs: a safety number
// both people see the same, and a QR code either can scan from the other's
// screen. A server that answered a lookup with a key of its own would show
// a different number on each side.

import { useEffect, useRef, useState } from "react";
import { Client } from "./client";
import { Setting } from "./Manage";
import { Dialog } from "./ui/Dialog";
import { ScanQrCodeIcon, ShieldCheckIcon } from "./icons";
import type { Contacts, KeyChange } from "./protocol";

/// The part of the Barcode Detection API used here, which TypeScript's DOM
/// types don't include yet.
interface BarcodeDetectorLike {
  detect(source: HTMLVideoElement): Promise<{ rawValue: string }[]>;
}
type BarcodeDetectorClass = new (options: { formats: string[] }) => BarcodeDetectorLike;

function detectorClass(): BarcodeDetectorClass | null {
  return (globalThis as { BarcodeDetector?: BarcodeDetectorClass }).BarcodeDetector ?? null;
}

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
    <div className="banner key-change" role="status">
      <span>
        {change.name}'s safety number changed. This happens when they change their keys, or when someone else is
        trying to pose as them.{" "}
        {change.hold
          ? `You verified ${change.name} before, so sending is paused. Check the new number with them, or continue.`
          : `Check it with them if it matters.`}
      </span>
      <button type="button" onClick={() => void client.request({ op: "keyChangeSeen", identity: change.identity })}>
        {change.hold ? "Continue" : "OK"}
      </button>
    </div>
  );
}

const RESULTS = {
  matches: (name: string) => `The codes match. ${name} is verified.`,
  differs: (name: string) =>
    `This code doesn't match. It may not be ${name}'s code, or someone may be in between you. Don't mark ${name} as verified.`,
  unreadable: () => "That isn't a ComVOIP verification code. Try again.",
};

/// Shows the safety number and this side's QR code for the person with
/// hex identity key `identity`, scans theirs where the browser can, and
/// marks them verified or not.
export function VerifyDialog({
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
  const [result, setResult] = useState<string | null>(null);
  const [scanning, setScanning] = useState(false);
  const verified = contacts.verified.includes(identity);
  const canScan = detectorClass() !== null && navigator.mediaDevices !== undefined;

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
      setResult(RESULTS[found](name));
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
        {scanning && <Scanner onCode={(code) => void scanned(code)} onError={(m) => {
              setScanning(false);
              setError(m);
            }} />}
        {result && <p role="status">{result}</p>}
        {error && (
          <p className="error" role="alert">
            {error}
          </p>
        )}
        {canScan && (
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
        <div className="actions">
          {verified ? (
            <button type="button" className="primary" onClick={onClose}>
              Done
            </button>
          ) : (
            <>
              <button type="button" onClick={onClose}>
                Cancel
              </button>
              <button
                type="button"
                className="primary"
                disabled={!shown}
                onClick={() => void act(() => client.request({ op: "setVerified", identity, verified: true }))}
              >
                Mark as verified
              </button>
            </>
          )}
        </div>
      </div>
    </Dialog>
  );
}

/// The camera's picture, read for a QR code until one is found.
function Scanner({ onCode, onError }: { onCode: (code: string) => void; onError: (message: string) => void }) {
  const video = useRef<HTMLVideoElement>(null);
  const handlers = useRef({ onCode, onError });
  handlers.current = { onCode, onError };
  useEffect(() => {
    const Detector = detectorClass();
    if (!Detector) return;
    const detector = new Detector({ formats: ["qr_code"] });
    let stream: MediaStream | null = null;
    let timer: ReturnType<typeof setTimeout> | null = null;
    let stopped = false;
    const look = async () => {
      if (stopped || !video.current) return;
      try {
        const [found] = await detector.detect(video.current);
        if (found && !stopped) {
          stopped = true;
          handlers.current.onCode(found.rawValue);
          return;
        }
      } catch {
        // A frame not ready yet: look at the next one.
      }
      timer = setTimeout(() => void look(), 250);
    };
    navigator.mediaDevices
      .getUserMedia({ video: { facingMode: "environment" } })
      .then(async (s) => {
        stream = s;
        if (stopped || !video.current) {
          for (const track of s.getTracks()) track.stop();
          return;
        }
        video.current.srcObject = s;
        await video.current.play();
        void look();
      })
      .catch(() => {
        if (!stopped) handlers.current.onError("The camera couldn't be opened. Allow it for this site, or compare the numbers.");
      });
    return () => {
      stopped = true;
      if (timer) clearTimeout(timer);
      for (const track of stream?.getTracks() ?? []) track.stop();
    };
  }, []);
  return <video ref={video} className="scanner" muted playsInline aria-label="Camera, looking for their code" />;
}
