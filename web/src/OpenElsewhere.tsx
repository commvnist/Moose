// A private server's own link, for another device of the person's: without it
// a new browser or app gets a blank page there.

import { useEffect, useState } from "react";
import { Setting } from "./ui/Setting";
import { client } from "./session";
import { CopyButton, useCopy } from "./ui/Copy";
import { Dialog } from "./ui/Dialog";
import { FormEnd } from "./ui/FormEnd";

type Own = { link: string; qr: string };

/// Shown only while this server is private.
export function OpenElsewhere() {
  const [own, setOwn] = useState<Own | null>(null);
  const [open, setOpen] = useState(false);
  useEffect(() => {
    let live = true;
    client.request<Own | null>({ op: "ownLink" }).then((link) => live && setOwn(link), () => undefined);
    return () => {
      live = false;
    };
  }, []);
  if (!own) return null;
  return (
    <>
      <Setting name="Open on another device" about="This server is private. A new device needs its link first, then you sign in there.">
        <button type="button" aria-label="Open on another device…" onClick={() => setOpen(true)}>
          Show link…
        </button>
      </Setting>
      {open && <OwnLink own={own} onClose={() => setOpen(false)} />}
    </>
  );
}

function OwnLink({ own, onClose }: { own: Own; onClose: () => void }) {
  const copying = useCopy(own.link, "link");
  return (
    <Dialog title="Open on another device" onClose={onClose}>
      <div className="stack">
        <p>
          To use Moose in the other device's browser, scan this with its camera, or open the link there. To use the app, send
          yourself the link and paste it on the app's first page: a camera only opens the browser.
        </p>
        <img className="qr" src={`data:image/svg+xml;charset=utf-8,${encodeURIComponent(own.qr)}`} alt="QR code of the link below" />
        <div className="copy-row">
          <input readOnly value={own.link} aria-label="This server's link" onFocus={(e) => e.target.select()} />
          <CopyButton copying={copying} />
        </div>
        {copying.failure}
        <p className="muted">Anyone who has this link can see that this server exists. It signs nobody in.</p>
        <FormEnd action="Done" onAction={onClose} />
      </div>
    </Dialog>
  );
}
