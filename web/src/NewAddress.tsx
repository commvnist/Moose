// The server moves to another address: where its owner signs that, and what
// everybody is told before and after.

import { useState } from "react";
import { act, type Community } from "./community";
import { goThere } from "./entry/SignedOut";
import { useNotice } from "./notices";
import { client } from "./session";
import { parseHost, serverName } from "./shared/links";
import type { Screen } from "./shared/protocol";
import { Dialog } from "./ui/Dialog";
import { FormEnd } from "./ui/FormEnd";
import { Told } from "./ui/Notice";
import { Setting } from "./ui/Setting";

/// The address this server is to be at, where that isn't this one.
export function addressToCome(community: Pick<Community, "newAddress"> | null | undefined): string | null {
  const to = community?.newAddress;
  return to && to !== location.host && to !== serverName(location.host) ? to : null;
}

/// For the community's owner.
export function NewAddress({ screen, community }: { screen: Screen; community: Community }) {
  const [open, setOpen] = useState(false);
  const to = addressToCome(community);
  return (
    <>
      <Setting
        name="Server address"
        about={to ? `The server moves to ${to}. Everybody's app goes there once this one is closed.` : `The server is at ${serverName(location.host)}.`}
      >
        {to && (
          <button type="button" onClick={() => void act(client, { kind: "newAddress" })}>
            It stays here…
          </button>
        )}
        <button type="button" onClick={() => setOpen(true)}>
          {to ? "Change…" : "Move…"}
        </button>
      </Setting>
      {open && <NameIt screen={screen} onClose={() => setOpen(false)} />}
    </>
  );
}

function NameIt({ screen, onClose }: { screen: Screen; onClose: () => void }) {
  const [typed, setTyped] = useState("");
  const [busy, setBusy] = useState(false);
  const address = parseHost(typed.trim().replace(/^https?:\/\//i, "").replace(/\/$/, ""));
  const same = !!address && (address === location.host || address === serverName(location.host));
  return (
    <Dialog title="Move to another address" onClose={onClose}>
      <form
        className="stack"
        onSubmit={async (e) => {
          e.preventDefault();
          if (!address || same || busy) return;
          setBusy(true);
          const named = await act(client, { kind: "newAddress", address });
          setBusy(false);
          if (named) onClose();
        }}
      >
        <p>
          Say here where the server will be, a day or more before you move it. People's apps then get ready, and go there by
          themselves once this one is closed. They don't go anywhere that you didn't sign.
        </p>
        <p className="muted">
          At the new address everybody signs in once more, with their password and account code or their recovery key. How to
          move the server itself is in the guide, under "Move to another address".
        </p>
        <label>
          <span>New address</span>
          <input value={typed} onChange={(e) => setTyped(e.target.value)} placeholder="chat.example.org" autoCapitalize="none" spellCheck={false} autoFocus data-autofocus />
        </label>
        {same && <p className="error">The server is there already.</p>}
        <Told fresh notice={screen.notice} failures={screen.failures} />
        <FormEnd action="Continue" busy={busy && "Saving…"} disabled={!address || same} onCancel={onClose} />
      </form>
    </Dialog>
  );
}

/// What everybody is told of it.
export function MoveNotices({ screen }: { screen: Screen }) {
  const { moved } = screen;
  const to = addressToCome(screen.view?.community);
  const here = serverName(location.host);
  useNotice(
    !moved &&
      to !== null && {
        id: `new-address:${to}`,
        level: "tip",
        name: "Your server moves",
        text: `${here} moves to ${to}. There you sign in once more on each device, with your password and account code, or your recovery key. Look now whether you have them, and open Moose once on each of your devices before the move.`,
        actions: [],
      },
  );
  useNotice(
    moved && {
      id: "moved",
      level: "act",
      name: "Your server moved",
      text:
        moved === "unclear"
          ? `${here} is closed, and this device can't tell where it went. Ask whoever runs it for the new address, and sign in there. Nothing on this device is lost.`
          : moved.there
            ? `${here} is at ${moved.address} now. Nothing new comes here.`
            : `${here} is moving to ${moved.address}, and isn't there yet. This device looks again by itself.`,
      actions: moved !== "unclear" && moved.there ? [{ label: "Go there", run: () => goThere(moved.page) }] : [],
    },
  );
  return null;
}
