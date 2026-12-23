// A screen as the worker first sends it: signed in, online, with nothing
// open. Fakes spread it and set what their test reads, so a field added to
// Screen is named by the type checker here instead of timing a test out.

import type { Screen } from "../../src/protocol";

export function baseScreen(): Screen {
  return {
    host: "",
    servers: [],
    connection: "online",
    view: null,
    messages: {},
    former: {},
    badges: {},
    loaded: {},
    pins: {},
    pending: [],
    uploads: [],
    ready: [],
    waiting: [],
    earlier: [],
    spans: {},
    inviteLink: null,
    callCheck: false,
    recovery: null,
    recoveryUntil: 0,
    vaultLocked: "unknown",
    renamed: null,
    stuckIn: [],
    warning: null,
    warningEnds: false,
    storageFails: false,
    signIn: null,
    startedOver: false,
    notice: null,
    halted: null,
    joinWaits: null,
    moveWaits: {},
    banner: null,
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
    copies: null,
  };
}
