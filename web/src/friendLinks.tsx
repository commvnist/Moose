// The friend link, by which others add this account: where it is shown, and what
// the app does with one it was opened with.

import { useEffect, useState } from "react";
import { APP } from "./shared/name";
import { client } from "./session";
import { useStrict } from "./Stricter";
import { Setting } from "./ui/Setting";
import { CopyButton, useCopy } from "./ui/Copy";

/// The link others add this account by, under Friends.
export function YourFriendLink() {
  const [link, setLink] = useState("");
  useEffect(() => {
    client.request<string>({ op: "friendLink" }).then(setLink, () => undefined);
  }, []);
  const copying = useCopy(link, "link");
  const noStrangers = useStrict("noStrangers");
  if (!link) return null;
  return (
    <section aria-label="Your friend link">
      <Setting name="Your friend link" about="Whoever adds you by it gets you and nobody posing as you, as long as nobody changed the link on its way. Send it another way, such as by text or email.">
        <CopyButton copying={copying} label="Copy" />
      </Setting>
      {noStrangers && (
        <p className="fine">
          You take no friend requests from strangers, so you aren't told when someone adds you by it. Ask for theirs and add them
          too: then you're friends.
        </p>
      )}
      {copying.failure && <input readOnly value={link} aria-label="Your friend link" onFocus={(e) => e.target.select()} />}
      {copying.failure}
    </section>
  );
}

/// The friend link the app was opened with, until it is sent: the field that
/// adds friends starts with it, and nothing goes out before the person says so.
export const openedLink: { text: string | null } = { text: null };

/// For someone who opened a friend link where they aren't signed in: whose it
/// is, and the way to use it in their own Moose, wherever that is.
export function FriendLinkHere({ link, name }: { link: string; name: string }) {
  const copying = useCopy(link, "link");
  return (
    <>
      <h1>Add {name || "someone"} as a friend</h1>
      <p className="muted">
        Copy this link, then paste it in your own {APP} under Friends. It works there if your account is on {location.hostname} too.
      </p>
      <input readOnly value={link} aria-label="Friend link" onFocus={(e) => e.target.select()} />
      <CopyButton copying={copying} label="Copy the link" className="primary" />
      {copying.failure}
    </>
  );
}
