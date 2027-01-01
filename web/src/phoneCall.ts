// The Android app keeps a call going while the person is in another app or
// the screen is locked (InCall.java), for which it has to know of the call.

import type { Calls } from "./call";
import { callBridge } from "./platform/androidBridges";

export interface PhoneCall {
  /// How this device's call stands; "none" once it is over.
  state(how: "connecting" | "connected" | "none"): void;
}

export function keepOnPhone(calls: Pick<Calls, "subscribe" | "snapshot" | "leave">) {
  const phone = callBridge();
  if (!phone) return;
  let told = "none";
  calls.subscribe(() => {
    const { call } = calls.snapshot();
    // One that is reconnecting is kept as it was.
    const how = !call ? "none" : call.status === "connecting" ? "connecting" : "connected";
    if (how === told) return;
    told = how;
    phone.state(how);
  });
  // "Leave" in the app's notification.
  addEventListener("moosecallleave", () => void calls.leave());
}
