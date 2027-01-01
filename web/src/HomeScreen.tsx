// Safari, and every browser on an iPhone, deletes what a site stored after 7
// days without a visit, but not what an app on the Home Screen or in the Dock
// did. That app has a storage of its own, so it comes before the account does.

import { useState, type FormEvent } from "react";
import { arrivedWith, openedAt } from "./arrive";
import { forgetsUnvisited } from "./keep";
import { behindDoor, splitDoor, typedUrl } from "./shared/links";
import { APP } from "./shared/name";
import { platform } from "./platform";
import { CopyButton, useCopy } from "./ui/Copy";
import { Notice } from "./ui/Notice";

/// Before an account is made or used: to add the app first. `link`: the page
/// was opened by a link that the app then needs, as it starts without one.
export function AddFirst({ link }: { link?: boolean }) {
  const copying = useCopy(arrivedWith ? behindDoor(openedAt.href, arrivedWith) : openedAt.href, "link");
  if (!forgetsUnvisited) return null;
  return (
    <div className="stack">
      <p>
        First add {APP} to your Home Screen or Dock: press Share, then “Add to Home Screen” or “Add to Dock”, and go on
        there. In this browser, your messages are deleted after 7 days without a visit.
        {link && ` Copy this link first: ${APP} asks for it there.`}
      </p>
      {link && (
        <div>
          <CopyButton copying={copying} label="Copy this link" />
        </div>
      )}
      {copying.failure}
    </div>
  );
}

/// Before friends are asked for an account, which takes over 7 days: what asks
/// for it is kept on this device alone.
export function KeepsAsking({ asked }: { asked?: boolean }) {
  if (!forgetsUnvisited) return null;
  return asked ? (
    <p>Open this page every few days until then, or this browser deletes your request.</p>
  ) : (
    <p>
      Ask from {APP} on your Home Screen or Dock. In this browser, your request is deleted after 7 days without a visit: if you ask
      here, open this page every few days.
    </p>
  );
}

const startsAlone = !platform.inApp && matchMedia("(display-mode: standalone)").matches;

/// On the first page of the app from a Home Screen, which has no address bar:
/// the invite or setup link to go on with.
export function PasteLink() {
  const [text, setText] = useState("");
  const [error, setError] = useState<string | null>(null);
  if (!startsAlone) return null;
  function go(event: FormEvent) {
    event.preventDefault();
    const link = opens(text);
    if (typeof link === "string") setError(link);
    else location.assign(link);
  }
  return (
    <form className="stack" onSubmit={go}>
      <label>
        <span>Invite link</span>
        <input value={text} onChange={(e) => setText(e.target.value)} placeholder="Paste the link you were sent" autoComplete="off" spellCheck={false} />
      </label>
      {error && <Notice kind="error">{error}</Notice>}
      <button type="submit" disabled={!text.trim()}>
        Continue
      </button>
    </form>
  );
}

/// The address `text` leads to here, or why it doesn't.
function opens(text: string): URL | string {
  const not = `That isn't an invite link. They look like ${location.origin}/invite#…`;
  let url: URL;
  try {
    url = new URL(typedUrl(text));
  } catch {
    return not;
  }
  if (!/^\/(invite|claim)$/.test(new URL(splitDoor(url.href).url).pathname) || url.hash.length < 2) return not;
  if (url.origin !== location.origin) return `That invite is for ${url.host}. Open it in your browser, and add that page to your Home Screen or Dock.`;
  return url;
}
