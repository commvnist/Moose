// Calls on networks that let web pages through and nothing else.
//
// A call's sound and pictures go straight to the call server, at ports of
// their own. A server that shares the web's port with it (`moosed front`,
// crates/server/src/front.rs) takes them there too, and there alone such a
// network lets them pass. So where nothing has connected after a moment, the
// browser is offered the call server's TCP address once more, at the port
// this call's own first answer came from. Where calls work, nothing changes;
// a server that doesn't share its port refuses the try.

/// How long the usual ways have, and when to look again for an address that
/// came late or a network that changed.
const LOOK_AFTER_MS = [2_000, 4_000, 7_000];

/// The port `url`, a call server's address, is reached at; null where that
/// isn't the web's kind.
export function webPort(url: string): number | null {
  const { protocol, port } = new URL(url);
  return protocol === "wss:" ? Number(port || 443) : null;
}

/// The TCP addresses in `sdp`, what the call server told of itself, once
/// more at `port`, each after every way that is there already.
export function atPort(sdp: string, port: number): RTCIceCandidateInit[] {
  const out: RTCIceCandidateInit[] = [];
  const [session, ...media] = sdp.split(/\r\n(?=m=)/);
  const told = (part: string, name: string) => new RegExp(`^a=${name}:(.*)$`, "m").exec(part)?.[1]?.trim();
  for (const part of media) {
    const sdpMid = told(part, "mid");
    const usernameFragment = told(part, "ice-ufrag") ?? told(session!, "ice-ufrag");
    if (sdpMid === undefined || !usernameFragment) continue;
    for (const [, line] of part.matchAll(/^a=(candidate:.* tcptype passive.*?)\s*$/gm)) {
      const [foundation, component, protocol, , address, was, ...rest] = line!.split(" ");
      if (component !== "1" || Number(was) === port) continue;
      out.push({ candidate: [`${foundation}${port}`, component, protocol, 1, address, port, ...rest].join(" "), sdpMid, usernameFragment });
    }
  }
  return out;
}

const connected = (c: RTCPeerConnection) => ["connected", "completed", "closed"].includes(c.iceConnectionState);

/// Has every connection this page makes from now on go by the web's port
/// `port()` where it can't otherwise; null: not now.
export function alsoByWeb(port: () => number | null) {
  const connection = RTCPeerConnection.prototype;
  const set = connection.setRemoteDescription as (d: RTCSessionDescriptionInit) => Promise<void>;
  const looks = new WeakMap<RTCPeerConnection, ReturnType<typeof setTimeout>[]>();
  connection.setRemoteDescription = async function (this: RTCPeerConnection, d: RTCSessionDescriptionInit) {
    await set.call(this, d);
    const by = port();
    if (by === null || connected(this)) return;
    looks.get(this)?.forEach(clearTimeout);
    const offered = new Set<string>();
    const look = () => {
      if (connected(this)) return;
      for (const candidate of atPort(this.remoteDescription?.sdp ?? "", by)) {
        const key = `${candidate.usernameFragment} ${candidate.candidate}`;
        if (offered.has(key)) continue;
        offered.add(key);
        // Browsers take no address of a private network at the web's port.
        void this.addIceCandidate(candidate).catch(() => undefined);
      }
    };
    looks.set(this, LOOK_AFTER_MS.map((ms) => setTimeout(look, ms)));
  } as typeof connection.setRemoteDescription;
}
