// Starting a group conversation.

import { useState } from "react";
import { client } from "../session";
import { Dialog } from "../ui/Dialog";
import { FormEnd } from "../ui/FormEnd";
import { Notice } from "../ui/Notice";
import { GROUP_SIZE } from "../shared/protocol";
import type { HomeScreen } from "../shared/protocol";
import { PickFriends } from "./GroupDetails";

export function StartGroup({ home, onClose }: { home: HomeScreen; onClose: () => void }) {
  const [chosen, setChosen] = useState<string[]>([]);
  const [name, setName] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  return (
    <Dialog title="Start a group" onClose={onClose}>
      <form
        className="stack"
        onSubmit={(e) => {
          e.preventDefault();
          setBusy(true);
          setError(null);
          client
            .request({ op: "startGroup", identities: chosen, name })
            .then(onClose, (e: Error) => setError(e.message))
            .finally(() => setBusy(false));
        }}
      >
        <label>
          Group name
          <input value={name} onChange={(e) => setName(e.target.value)} maxLength={100} placeholder="Weekend plans" />
        </label>
        {home.friends.length > 0 ? (
          <PickFriends friends={home.friends} room={GROUP_SIZE - 1} chosen={chosen} onChange={setChosen} />
        ) : (
          <p className="muted">A group is made of friends. Add one by their friend link under Friends first.</p>
        )}
        {error && (
          <Notice kind="error">{error}</Notice>
        )}
        <FormEnd action="Start group" disabled={busy || chosen.length === 0 || !name.trim()} onCancel={onClose} />
      </form>
    </Dialog>
  );
}
