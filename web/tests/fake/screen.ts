// A screen as the worker first sends it: signed in, online, with nothing
// open. Fakes spread it and set what their test reads, so a field added to
// Screen is named by the type checker here instead of timing a test out.

import type { Screen } from "../../src/shared/protocol";
import { strictOf } from "../../src/shared/strict";

export function baseScreen(): Screen {
  return {
    host: "",
    strict: strictOf([]),
    servers: [],
    connection: "online",
    view: null,
    messages: {},
    former: {},
    badges: {},
    loaded: {},
    goneThread: null,
    pins: {},
    pending: [],
    uploads: [],
    ready: [],
    waiting: [],
    awaits: {},
    lacking: [],
    earlier: [],
    spans: {},
    inviteLink: null,
    callCheck: false,
    recovery: null,
    recoveryUntil: 0,
    recoveryState: "held",
    wrote: true,
    recoveryCopied: false,
    vaultLocked: "unknown",
    renamed: null,
    stuckIn: [],
    keyTakenIn: [],
    warning: null,
    warningEnds: false,
    repairable: null,
    storageFails: null,
    signIn: null,
    startedOver: false,
    notice: null,
    halted: null,
    joinWaits: null,
    joinsAgain: false,

    failures: 0,
    reports: [],
    closedReports: [],
    atHome: false,
    contacts: { verified: [], changed: [] },
    blocked: { keys: [], people: [] },
    places: {},
    home: null,
    status: null,
    notify: null,
  };
}
