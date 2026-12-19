// Which call endings the app rejoins after by itself, by LiveKit's own
// disconnect reasons.

import { test, expect } from "@playwright/test";
import { DisconnectReason } from "@livekit/protocol";
import { rejoins } from "../src/callReconnect";

test("a dropped call is rejoined, one that someone ended on purpose is not", () => {
  const rejoined = (reason: DisconnectReason | undefined) => rejoins(reason, DisconnectReason);
  // LiveKit gives no reason when its own reconnecting gives up.
  expect(rejoined(undefined)).toBe(true);
  for (const dropped of [
    DisconnectReason.UNKNOWN_REASON,
    DisconnectReason.SIGNAL_CLOSE,
    DisconnectReason.CONNECTION_TIMEOUT,
    DisconnectReason.MEDIA_FAILURE,
    DisconnectReason.SERVER_SHUTDOWN,
    DisconnectReason.MIGRATION,
    DisconnectReason.STATE_MISMATCH,
  ])
    expect(rejoined(dropped), DisconnectReason[dropped]).toBe(true);
  for (const meant of [
    DisconnectReason.CLIENT_INITIATED,
    DisconnectReason.PARTICIPANT_REMOVED,
    DisconnectReason.ROOM_DELETED,
    DisconnectReason.ROOM_CLOSED,
    DisconnectReason.DUPLICATE_IDENTITY,
  ])
    expect(rejoined(meant), DisconnectReason[meant]).toBe(false);
});
