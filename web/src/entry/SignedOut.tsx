// The frame of a page shown while nobody is signed in here.

import { appServers } from "../appServers";
import { Leaving } from "../Leaving";
import { Centered } from "../ui/Card";

/// A page shown while nobody is signed in here: in the apps with the way back
/// to their first page, as a server typed or opened by mistake has no other.
/// `saysLeaving`: the page itself says what isn't deleted yet.
export function SignedOut({ children, saysLeaving }: { children: React.ReactNode; saysLeaving?: boolean }) {
  return (
    <Centered>
      {children}
      {!saysLeaving && <Leaving />}
      {appServers && (
        <button type="button" className="link" onClick={() => appServers!.show("")}>
          Use another server
        </button>
      )}
    </Centered>
  );
}
