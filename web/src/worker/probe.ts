// Times a server's round trips, for choosing a call's server and for placing
// conversations.

import { fetch } from "../shared/ways";
import { server_card } from "../wasm/moose_wasm.js";

/// Round trips timed per server; the median counts.
export const PROBES = 5;

/// The whole of a server's card and probes, and a ticket's redeem.
export const CALL_SERVER_TIMEOUT_MS = 3_000;

/// What a server's card says it does for others, and the median of
/// `PROBES` round trips to it, timed after reading the card over the same
/// connection; null when it doesn't answer within the time allowed.
export async function timeServer(
  origin: string,
  domain: string,
): Promise<{ ms: number; calls: boolean; members: boolean; card: Uint8Array } | null> {
  const signal = AbortSignal.timeout(CALL_SERVER_TIMEOUT_MS);
  try {
    const response = await fetch(`${origin}/.well-known/moose/server`, { signal });
    if (!response.ok) return null;
    const card = new Uint8Array(await response.arrayBuffer());
    const read = JSON.parse(server_card(card)) as { domain: string; calls: boolean; members: boolean };
    if (read.domain !== domain) return null;
    const times: number[] = [];
    for (let i = 0; i < PROBES; i++) {
      const start = performance.now();
      const probe = await fetch(`${origin}/v1/probe`, { cache: "no-store", signal });
      if (probe.status !== 204) return null;
      times.push(performance.now() - start);
    }
    times.sort((a, b) => a - b);
    return { ms: times[Math.floor(times.length / 2)], calls: read.calls, members: read.members, card };
  } catch {
    return null;
  }
}
