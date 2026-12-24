import type { Client } from "./client";

/// Registers the service worker (sw/sw.js) that lets the app open with no
/// network, and calls `onUpdate` when a worker of another release takes
/// over this tab's page while it is open. The desktop and Android apps
/// serve their own files, so they have none.
let started = false;

/// Has a new worker that still waits ask again to be let in. It asks once
/// as it installs, but Chromium forgets that when a request reaches the
/// worker before it in the same moment, and the new one would wait minutes.
function letIn(registration: ServiceWorkerRegistration | undefined) {
  // A browser that registers no workers, as one driven for tests may,
  // answers nothing.
  if (!registration) return;
  let next = 0;
  const ask = () => {
    if (!registration.waiting) return;
    registration.waiting.postMessage("enter");
    clearTimeout(next);
    next = window.setTimeout(ask, 5000);
  };
  const follow = () => {
    const worker = registration.installing;
    worker?.addEventListener("statechange", () => {
      if (worker.state === "installed") next = window.setTimeout(ask, 1000);
    });
  };
  registration.addEventListener("updatefound", follow);
  follow();
  ask();
}

/// Called when this tab's release is no longer the current one.
let updated: (() => void) | null = null;

/// Calls `updated` when the worker in charge serves another release than
/// this tab's.
function compare() {
  const worker = navigator.serviceWorker?.controller;
  if (!worker || !updated) return;
  // This page's own script, by the name the build gave it.
  const mine = new URL(import.meta.url).pathname.slice(1);
  const onUpdate = updated;
  const channel = new MessageChannel();
  channel.port1.onmessage = (event: MessageEvent<string[]>) => {
    if (!event.data.includes(mine)) onUpdate();
  };
  worker.postMessage("assets", [channel.port2]);
}

/// For a part of the app fetched when first used (LiveKit, the emoji) that
/// failed to load: when a newer release has taken over since this tab
/// opened, the file is gone with its release, and the tab offers a reload.
export function loadFailed() {
  compare();
}

/// Whether the server gives another release than the one this tab runs,
/// `mine` being the tab's own script. False where it can't be told.
export async function replaced(mine = new URL(import.meta.url).pathname.slice(1)): Promise<boolean> {
  if (import.meta.env.VITE_MOOSE_PACKAGED === "1") return false;
  try {
    const response = await fetch("/", { cache: "no-store", signal: AbortSignal.timeout(5000) });
    if (!response.ok) return false;
    const page = await response.text();
    // A private server's page for strangers names none.
    return page.includes("/assets/") && !page.includes(mine);
  } catch {
    return false;
  }
}

/// How long the app has been online before the files only a call needs are
/// fetched (sw/sw.js, `LATE`), and how long until they are asked for again.
const QUIET_MS = 15_000;
const AGAIN_MS = 60 * 60_000;

/// Has the service worker fetch what it left out, once what the app needs
/// first has had the network to itself.
export function finishOffline(client: Pick<Client, "onScreen">) {
  if (import.meta.env.VITE_MOOSE_PACKAGED === "1" || !("serviceWorker" in navigator)) return;
  let online = false;
  let timer = 0;
  const rest = () => {
    navigator.serviceWorker.controller?.postMessage("rest");
    timer = window.setTimeout(rest, AGAIN_MS);
  };
  const wait = () => {
    clearTimeout(timer);
    if (online) timer = window.setTimeout(rest, QUIET_MS);
  };
  client.onScreen(({ connection }) => {
    if (online === (connection === "online")) return;
    online = !online;
    wait();
  });
  // The next release's worker may lack its own.
  navigator.serviceWorker.addEventListener("controllerchange", wait);
}

export function startOffline(onUpdate: () => void) {
  if (started || import.meta.env.VITE_MOOSE_PACKAGED === "1" || !("serviceWorker" in navigator)) return;
  started = true;
  updated = onUpdate;
  navigator.serviceWorker.addEventListener("controllerchange", compare);
  const registered = navigator.serviceWorker.register("/sw.js", { scope: "/" });
  registered.catch((e: unknown) => console.warn("the app won't open offline: its service worker wasn't registered", e));
  void registered.then(letIn, () => undefined);
  // Browsers look for a new release on each visit; a tab left open looks
  // hourly, when back online and when shown again, from the start, so a
  // tab shown again while still registering looks too.
  const look = () =>
    void registered
      .then((registration: ServiceWorkerRegistration | undefined) => registration?.update())
      .catch((e: unknown) => console.warn("couldn't look for a new release", e));
  setInterval(look, 60 * 60_000);
  addEventListener("online", look);
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "visible") look();
  });
}
