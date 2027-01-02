// The server of this page went on at another address.

import { appServers } from "../appServers";
import { APP } from "../shared/name";
import { behindDoor, originOf, serverName } from "../shared/links";
import { openedAt } from "../arrive";
import { Centered, Logo } from "../ui/Card";
import { SignedOut } from "./SignedOut";

/// Goes to `page`, one of the server at the new address: in the apps by their
/// first page, where the person says that they want to add it.
export function goThere(page: string) {
  if (appServers) appServers.show(page);
  else location.assign(page);
}

/// Shown in place of the app once this device saw that its server is at
/// `page` now, until the person goes there or looks at what is here. Nothing is
/// deleted.
export function Moved({ address, page, onKeep }: { address: string; page: string; onKeep: () => void }) {
  return (
    <Centered>
      <Logo />
      <h1>
        {serverName(location.host)} is now at {address}
      </h1>
      <p className="muted">Its owner signed that, and this device saw that it's the same server.</p>
      <p>
        Sign in there once on each of your devices, with your name, your password and your account code. Your recovery key works
        too. Your friends, conversations and community are there.
      </p>
      <p className="muted">
        What this device keeps stays here, with anything that wasn't sent yet. Once you're signed in there, sign out here to
        delete it.
      </p>
      <div className="row">
        <button type="button" onClick={onKeep}>
          Look at what is here
        </button>
        <button type="button" className="primary" onClick={() => goThere(page)}>
          Go to {address}
        </button>
      </div>
    </Centered>
  );
}

/// The same for somebody who isn't signed in here, whose device can't check
/// it. A link they opened goes along.
export function ClosedHere({ address }: { address: string }) {
  const { pathname, search, hash } = openedAt;
  const there = new URL(`${pathname}${search}${hash}`, originOf(address));
  const door = openedAt.door;
  return (
    <SignedOut>
      <Logo />
      <h1>{serverName(location.host)} is closed</h1>
      <p>It says that it goes on at {address}.</p>
      <p className="muted">
        {APP} can't check that here, as you aren't signed in. If you didn't expect it, ask whoever runs the server, or who
        sent you here.
      </p>
      <button type="button" className="primary" onClick={() => goThere(door ? behindDoor(there.href, door) : there.href)}>
        Go to {address}
      </button>
    </SignedOut>
  );
}
