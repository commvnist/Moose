// What is shown where what this device stored can't be read, or is gone.

import { useEffect, useState } from "react";
import { onceLeft, useOnceLeft } from "../Leaving";
import { APP } from "../shared/name";
import { client } from "../session";
import { Logo } from "../ui/Card";
import { Notice } from "../ui/Notice";
import { useRun } from "../settingsState";
import { dayOf } from "../shared/dates";
import { forgetsUnvisited, noteAccount, noteDamaged, wasDamaged } from "../keep";
import { damagedCopy, deleteCopy } from "../system";
import { platform } from "../platform";
import type { Opened } from "../shared/protocol";
import { SignedOut } from "./SignedOut";
import { triedAgain, noteReload } from "./reload";
import { SignIn } from "./SignInForms";
import { useInView } from "../ui/useInView";

const { inApp } = platform;

/// In place of the first page, where the account stored here can't be read:
/// `why`, and what helps. Nothing is deleted but at the person's word.
export function Unread({ why, onErased }: { why: string; onErased: (r: Opened) => void }) {
  const [asked, setAsked] = useState(false);
  const { busy: runs, error, run } = useRun();
  const [waits, waitForIt] = useOnceLeft(() => location.reload());
  const busy = runs || waits;
  const asks = useInView(asked);
  const erase = async () => {
    // Whatever ends this, the next start says what became of it, and where the
    // app's copy is.
    noteAccount();
    noteDamaged();
    const opened = await client.request<Opened>({ op: "eraseDamaged" }).catch(onceLeft(waitForIt));
    if (opened) onErased(opened);
  };
  return (
    <SignedOut>
      <Logo />
      <h1>Your account can't be opened on this device</h1>
      <p className="muted">{why}</p>
      {triedAgain && (
        <p className="error" role="alert">
          It still can't be read.
        </p>
      )}
      <button
        type="button"
        className="primary"
        disabled={busy}
        onClick={() => {
          noteReload();
          location.reload();
        }}
      >
        Try again
      </button>
      {asked ? (
        <>
          <p className="muted" ref={asks} tabIndex={-1}>
            Delete what {APP} stored here, and sign in again? Your account, communities and friends come back once you sign in with your password
            and account code, or your recovery key. Messages that are only on this device don't.
          </p>
          <button type="button" className="danger" disabled={busy} onClick={() => void run(erase)}>
            {busy ? "Deleting…" : "Delete it and sign in again"}
          </button>
          <button type="button" className="link" disabled={busy} onClick={() => setAsked(false)}>
            Keep it
          </button>
        </>
      ) : (
        <button type="button" className="link" onClick={() => setAsked(true)}>
          Sign in again instead…
        </button>
      )}
      {error && <Notice kind="error">{error}</Notice>}
    </SignedOut>
  );
}

/// Where the disk is full: an older copy the app made after a damage takes room
/// that they can have back.
export function CopyInTheWay() {
  const [step, setStep] = useState<"asked" | "busy" | "done" | "failed" | null>(null);
  const [made, setMade] = useState<number | null>(null);
  useEffect(() => void damagedCopy().then((copy) => setMade(copy !== "unknown" ? (copy?.made ?? null) : null)), []);
  const asks = useInView(step === "asked");
  if (made === null) return null;
  if (step === "done") return <p role="status">The copy is deleted. Reload to try again.</p>;
  return (
    <>
      <p className="muted">
        {APP} keeps a copy here of what was stored on this device before, made after a damage or a full disk on {dayOf(made / 1000)}. Deleting it
        frees some space.
      </p>
      {step === null && (
        <button type="button" className="link" onClick={() => setStep("asked")}>
          Delete that copy
        </button>
      )}
      {(step === "asked" || step === "busy") && (
        <>
          <p className="muted" ref={asks} tabIndex={-1}>
            Delete the copy? Messages that were only on this device may be in it. Nobody can bring them back then.
          </p>
          <button
            type="button"
            className="danger"
            disabled={step === "busy"}
            onClick={() => {
              setStep("busy");
              void deleteCopy().then((gone) => setStep(gone ? "done" : "failed"));
            }}
          >
            Delete the copy
          </button>
          <button type="button" className="link" disabled={step === "busy"} onClick={() => setStep(null)}>
            Keep it
          </button>
        </>
      )}
      {step === "failed" && (
        <p className="error" role="alert">
          The copy couldn't be deleted yet. {APP} tries again each time it starts.
        </p>
      )}
    </>
  );
}

/// For who was shut out while a copy of damaged storage couldn't be deleted.
export function CopyLeft() {
  return (
    <p className="muted">
      A copy {APP} made of what was stored here may still be on this device. To be sure, quit {APP} and delete the folder “Mended” where it keeps its data.
    </p>
  );
}

/// In place of the first page, where this device had an account and what the
/// app stored is gone: what happened, and the ways back in. `copy`: where the
/// app kept it a second time, as it was damaged. `erased`: the person had it
/// deleted just now.
export function Lost({ copy, erased, onDone, onWithout }: { copy?: Opened["copy"]; erased: boolean; onDone: () => void; onWithout: () => void }) {
  const [deleting, setDeleting] = useState<"asked" | "busy" | "done" | "failed" | null>(null);
  const asks = useInView(deleting === "asked");
  const [damaged] = useState(wasDamaged);
  if (copy) {
    return (
      <SignedOut>
        <Logo />
        <h1>What {APP} stored on this device was damaged</h1>
        <p className="muted">
          You weren't signed out: what was stored here couldn't be opened any more. Sign in, or use your recovery key, to use your account here
          again.{" "}
          {deleting === "done"
            ? "The copy of it is deleted."
            : `Messages that were only on this device may still be in the copy ${APP} kept in ${copy.at}. ${APP} can't open that copy, but somebody with the skill may. ${
                copy.until ? `It is deleted after ${dayOf(copy.until / 1000)}` : "It is deleted once an account has been open here for 30 days"
              }, and sooner if you sign out here or this device is removed from your account.`}
        </p>
        <SignIn onDone={onDone} />
        <button type="button" className="link" onClick={onWithout}>
          Go on without that account
        </button>
        {deleting === null && (
          <button type="button" className="link" onClick={() => setDeleting("asked")}>
            Delete that copy
          </button>
        )}
        {(deleting === "asked" || deleting === "busy") && (
          <>
            <p className="muted" ref={asks} tabIndex={-1}>
              Delete the copy? Messages that were only on this device then can't be brought back by anybody. Without it, nobody who uses this
              computer can get at them either.
            </p>
            <button
              type="button"
              className="danger"
              disabled={deleting === "busy"}
              onClick={() => {
                setDeleting("busy");
                void deleteCopy().then((gone) => setDeleting(gone ? "done" : "failed"));
              }}
            >
              Delete the copy
            </button>
            <button type="button" className="link" disabled={deleting === "busy"} onClick={() => setDeleting(null)}>
              Keep it
            </button>
          </>
        )}
        {deleting === "failed" && (
          <p className="error" role="alert">
            The copy couldn't be deleted yet. {APP} tries again each time it starts.
          </p>
        )}
      </SignedOut>
    );
  }
  return (
    <SignedOut>
      <Logo />
      <h1>
        What {APP} stored on this device {erased ? "is deleted" : damaged ? "was damaged" : "was deleted"}
      </h1>
      {erased ? (
        <p className="muted">Sign in, or use your recovery key, to use your account here again.</p>
      ) : damaged ? (
        <p className="muted">
          You weren't signed out. The damage couldn't be mended, and your account is gone from this device. Sign in to use it here again. Messages
          that were only on this device can't be brought back.
        </p>
      ) : (
        <p className="muted">
          You weren't signed out. {inApp ? "The system" : "Your browser"} may have deleted it, as it{" "}
          {forgetsUnvisited ? "does after 7 days without a visit, or when the disk is nearly full" : "can when the disk is nearly full"}
          , or a program that cleans up. Sign in to use your account here again. Messages that were only on this device can't be brought back.
        </p>
      )}
      <SignIn onDone={onDone} />
      <button type="button" className="link" onClick={onWithout}>
        Go on without that account
      </button>
    </SignedOut>
  );
}
