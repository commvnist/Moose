// Where a role stands among the others, and what it shows to someone who
// has it.

import { useEffect, useState } from "react";
import { Client } from "./client";
import { act, can, roleName, type Community } from "./community";
import { Setting } from "./ui/Setting";
import { P, rank } from "./shared/permissions";
import { Dialog } from "./ui/Dialog";
import { Notice } from "./ui/Notice";
import type { Channel, Role, RoleSees, Screen } from "./shared/protocol";

export function RolePlace({ client, screen, community, role }: { client: Client; screen: Screen; community: Community; role: Role }) {
  const [viewing, setViewing] = useState(false);
  // Listed highest first, with @everyone last; the log counts from it.
  const at = community.roles.findIndex((r) => r.id === role.id);
  const place = community.roles.length - 1 - at;
  const height = rank(community, screen.view!.me);
  const mayStand = (p: number) => p >= 1 && p < community.roles.length && place + 1 < height && p + 1 < height;
  const move = (to: number) => void act(client, { kind: "moveRole", role: role.id, position: to });
  return (
    <>
      {!role.everyone && community.roles.length > 2 && (
        <div className="role-order">
          <Setting name="Order" about="Members can change and remove only those whose highest role is below their own.">
            <div className="row">
              <button type="button" disabled={!mayStand(place + 1)} onClick={() => move(place + 1)}>
                Move up
              </button>
              <button type="button" disabled={!mayStand(place - 1)} onClick={() => move(place - 1)}>
                Move down
              </button>
            </div>
          </Setting>
        </div>
      )}
      <Setting name="View as this role" about="Which channels its members see, and what they can do there.">
        <button type="button" onClick={() => setViewing(true)}>
          View…
        </button>
      </Setting>
      {viewing && <ViewAs client={client} community={community} role={role} onClose={() => setViewing(false)} />}
    </>
  );
}

/// What someone can do in `channel` with `bits`, in a few words.
function allows(channel: Channel, bits: number): string {
  if (!can(bits, P.viewChannel)) return "Not shown to them";
  if (channel.kind === "voice") {
    if (!can(bits, P.connect)) return "Can see it, not join calls";
    return can(bits, P.speak) ? "Can join calls and speak" : "Can join calls and listen";
  }
  const writes = can(bits, P.sendMessages);
  return can(bits, P.manageMessages) ? `Can read${writes ? ", write" : ""} and manage messages` : writes ? "Can read and write" : "Can read";
}

function ViewAs({ client, community, role, onClose }: { client: Client; community: Community; role: Role; onClose: () => void }) {
  const [sees, setSees] = useState<RoleSees | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    client.request<RoleSees>({ op: "viewAs", role: role.id }).then(setSees, (e: Error) => setError(e.message));
  }, [client, role.id, community]);
  const name = roleName(role);
  const bits = (id: number) => sees?.find((s) => s.channel === id)?.permissions ?? 0;
  const inOrder = [null, ...community.categories.map((c) => c.id)].flatMap((category) =>
    community.channels.filter((c) => c.category === category),
  );
  return (
    <Dialog title={`View as ${name}`} onClose={onClose}>
      <div className="stack">
        <p className="muted">
          {role.everyone ? "Someone without any role" : "Someone with this role and no other"} sees this. People and roles added to a
          channel can see more.
        </p>
        {error && <Notice kind="error">{error}</Notice>}
        {sees && (
          <ul className="plain view-as" aria-label={`Channels as ${name} sees them`}>
            {inOrder.map((c) => (
              <li key={c.id} className={can(bits(c.id), P.viewChannel) ? undefined : "muted"}>
                <span dir="auto">{c.kind === "text" ? `#${c.name}` : c.name}</span>
                <small className="muted">{allows(c, bits(c.id))}</small>
              </li>
            ))}
          </ul>
        )}
      </div>
    </Dialog>
  );
}
