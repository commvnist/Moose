// The app's service worker, so the app opens at its origin with no
// network. The build fills in RELEASE and ASSETS (vite.config.ts).
//
// The page (HTML) is fetched from the network first and taken from the
// cache when the network fails, answers with a server error or takes over
// 0.8 seconds, so an open with the server up runs its current release.
// Files under /assets/ carry a hash in their names, so a cached copy is
// always right. Only page loads and files under /assets/ (this release's,
// and the release before's for a tab still running it) are answered here;
// everything else passes by.
//
// A browser lets the next release's worker in only once this one has
// nothing left to do, for up to five minutes. So nothing here may wait on
// the network without an end: one page request on a dead connection would
// keep the old release in charge of every tab. Nor on the browser's storage,
// which can stall: a page being opened would wait as long, and see nothing.

const RELEASE = __RELEASE__;
const ASSETS = __ASSETS__;
/// The app's mark, on its pages and on notifications.
const PICTURES = ["/favicon.svg", "/icon-192.png", "/badge.png"];
/// What only a call needs (vite.config.ts sees that these are all): a third
/// of the app, which someone new would wait for on a slow network. It is
/// fetched once the app has been quiet for a while ("rest").
const LATE = ASSETS.filter((a) => /^assets\/(livekit-client|callWorker|noiseWorklet)[^/]*$/.test(a));
/// Kept in a cache while its `LATE` files are missing. A cache without it is
/// whole: those of 0.10.0 and before hold every file and no mark.
const UNFINISHED = "/unfinished";
const CACHE = `moose-${RELEASE}`;
const PAGE = "/";
const PAGE_WAIT_MS = 800;
/// How long the browser's storage may take to give a file before the network
/// is asked, and how long where the network has nothing either.
const KEPT_WAIT_MS = 2_000;
const KEPT_LAST_MS = 20_000;
/// How long page loads may wait for a new worker to put things in order.
const ORDER_WAIT_MS = 3_000;
/// How long a new worker that wasn't let in waits before it asks again, and
/// how long the one before may take to answer it then.
const ENTER_AFTER_MS = 5_000;
const ENTER_WAIT_MS = 3_000;
/// How long the files for calls may take before they are given up for now.
const LATE_WAIT_MS = 120_000;
/// The paths the app is at (entry/route.tsx `route()`).
const PAGES = ["/", "/invite", "/claim", "/join", "/link", "/move", "/friend"];
/// A private server's link: its door comes first, and the server answers it
/// with a cookie and sends the browser on.
const THROUGH_DOOR = /^\/[0-9a-f]{32}(\/|$)/;

/// What `promise` gives, or undefined when it fails or takes over `ms`.
function within(promise, ms) {
  return Promise.race([promise.catch(() => undefined), new Promise((resolve) => setTimeout(resolve, ms))]);
}

self.addEventListener("install", (event) => {
  event.waitUntil(
    (async () => {
      const cache = await caches.open(CACHE);
      // The page kept must be this release's: one naming files this
      // release lacks (the server mid-release, say) fails the install, and
      // the worker before stays.
      const response = await fetch(PAGE, { cache: "no-store" });
      if (!response.ok) throw new Error(`the page answered ${response.status}`);
      const unkept = await notOwnPage(response.clone());
      if (unkept) throw new Error(unkept);
      // Before the page, which says that the rest is there. A worker that
      // differs in bytes alone may find them kept.
      const late = await Promise.all(LATE.map((a) => cache.match(`/${a}`)));
      if (late.some((kept) => !kept)) await cache.put(UNFINISHED, new Response(""));
      await cache.addAll([...PICTURES, ...ASSETS.filter((a) => !LATE.includes(a)).map((a) => `/${a}`)]);
      await cache.put(PAGE, response);
      await self.skipWaiting();
    })(),
  );
});

self.addEventListener("activate", (event) => {
  // No page is answered until this is over. A cache left behind goes with the
  // next release.
  event.waitUntil(within(Promise.all([order(), self.clients.claim()]), ORDER_WAIT_MS));
});

async function order() {
  // A tab still open on the release before asks for that release's
  // files under their own names (LiveKit as a call starts, the emoji
  // as the picker opens), and the server has them no more: its cache
  // stays until the release after next. Also where no tab is listed: one
  // still opening isn't, though its page has come from here already.
  // Only a cache whose install finished holds the page (put last), so
  // one left empty by a failed install never takes the place of the
  // release a tab runs. One still without its files for calls does: the
  // tab needs the rest. Caches are listed oldest first.
  const before = (await caches.keys()).filter((name) => name.startsWith("moose-") && name !== CACHE);
  const whole = [];
  for (const name of before) if (await (await caches.open(name)).match(PAGE)) whole.push(name);
  for (const name of before) if (name !== whole.at(-1)) await caches.delete(name);
}

/// Fetches the files left out at the install, all or none, so that whether
/// the first is there answers for the others.
let finishing = null;
function finish() {
  finishing ??= (async () => {
    const cache = await caches.open(CACHE);
    if (!(await cache.match(UNFINISHED))) return;
    const signal = AbortSignal.timeout(LATE_WAIT_MS);
    await cache.addAll(LATE.map((a) => new Request(`/${a}`, { signal })));
    await cache.delete(UNFINISHED);
  })()
    // Asked again by the page's next start, or its next hour.
    .catch((error) => console.warn("the files for calls aren't kept yet:", error))
    .finally(() => (finishing = null));
  return finishing;
}

/// Asks to be let in, a second time after the install. Chromium forgets that
/// first time when a request restarts the worker before as it gives way, which
/// then stays for up to five minutes; and it heeds only one more, however
/// often this asks. So that one waits until a tab just opening has what it
/// needs, and until the worker before runs: it is woken, and has just
/// answered.
let entering = null;
async function enter() {
  await new Promise((resolve) => setTimeout(resolve, ENTER_AFTER_MS));
  const before = self.registration.active;
  if (self.registration.waiting && before) {
    const channel = new MessageChannel();
    const answers = new Promise((resolve) => (channel.port1.onmessage = resolve));
    before.postMessage("assets", [channel.port2]);
    await within(answers, ENTER_WAIT_MS);
  }
  // Not waited for: it ends only once this worker is in charge.
  void self.skipWaiting();
}

/// Tells a page this release's assets, so it can tell whether the
/// release it runs is still current; and asks again to be let in, for a
/// page that finds this worker waiting (src/offline.ts). `rest`: the page
/// has been quiet, so what was left out can be fetched.
self.addEventListener("message", (event) => {
  if (event.data === "enter") event.waitUntil((entering ??= enter()));
  if (event.data === "rest") event.waitUntil(within(finish(), LATE_WAIT_MS));
  if (event.data === "assets" && event.ports[0]) event.ports[0].postMessage(ASSETS);
});

self.addEventListener("fetch", (event) => {
  const request = event.request;
  if (request.method !== "GET") return;
  const url = new URL(request.url);
  if (url.origin !== self.location.origin || THROUGH_DOOR.test(url.pathname)) return;
  if (request.mode === "navigate") {
    event.respondWith(page(event));
  } else if (ASSETS.includes(url.pathname.slice(1)) || PICTURES.includes(url.pathname)) {
    event.respondWith(asset(request));
  } else if (url.pathname.startsWith("/assets/")) {
    event.respondWith(earlier(request));
  }
});

function isPage(response) {
  return (response.headers.get("content-type") ?? "").startsWith("text/html");
}

/// Why `response` is no page of this release, or null when it is one: an
/// HTML page naming files under /assets/, all of them this release's.
async function notOwnPage(response) {
  if (!response.ok) return `the page answered ${response.status}`;
  if (!isPage(response)) return "the answer is no page";
  const names = [...(await response.text()).matchAll(/["'\/](assets\/[^"'\s>]+)/g)].map((m) => m[1]);
  if (names.length === 0) return "the page names none of the app's files";
  const missing = names.find((name) => !ASSETS.includes(name));
  return missing ? `the page names ${missing}, which this release doesn't have` : null;
}

/// Whether `response`, to a page of the app, is what a private server gives
/// whoever comes without its cookie: an empty page, and 404 elsewhere. It says
/// nothing of the app, which then finds its own way in (src/ways.ts).
async function shutOut(request, response) {
  if (!PAGES.includes(new URL(request.url).pathname)) return false;
  if (response.status === 404) return true;
  return response.status === 200 && !/["'\/]assets\//.test(await response.clone().text());
}

/// The page from the network; this release's kept page when the network
/// fails, answers with a server error (a proxy's 502 while the server is
/// down, say) or as a private server does to strangers, or hasn't sent all of it within 0.8 seconds, and then the
/// request is given up. A path that isn't the app (`/healthz`, say) passes
/// through as the server answers it, unless that answer is a server error
/// or comes after 0.8 seconds. A page from the network is kept only when it
/// is this release's, whose files the cache holds (a newer release's names
/// files it doesn't), so the kept page stays current with what the server
/// puts on it (its headers included) within the release.
async function page(event) {
  const storage = caches.open(CACHE);
  const asked = new AbortController();
  const fromNetwork = fetch(event.request, { signal: asked.signal }).then(async (response) => {
    // Read to its end, so a page that stops half way doesn't count.
    if (isPage(response)) await response.clone().text();
    return response;
  });
  const put = fromNetwork.then(async (response) => {
    // Both copies are taken now: once the page has its answer, the
    // response can no longer be copied.
    const copy = response.clone();
    if (!(await notOwnPage(response.clone()))) await (await storage).put(PAGE, copy);
  });
  event.waitUntil(within(put, KEPT_LAST_MS));
  const late = new Promise((resolve) => setTimeout(() => resolve(null), PAGE_WAIT_MS));
  const usable = fromNetwork.then(async (response) => response.status >= 500 || (await shutOut(event.request, response)) ? null : response).catch(() => null);
  const first = await Promise.race([usable, late]);
  if (first) return first;
  const looked = storage.then((cache) => cache.match(PAGE));
  const kept = await within(looked, KEPT_WAIT_MS);
  // Nothing kept: wait for the network after all, and fail as it does.
  if (!kept) return either(fromNetwork, looked, () => usable);
  asked.abort();
  return kept;
}

/// The network's answer, where it is `good`, or what the storage gives late,
/// whichever is first; the network's error or another answer only where
/// nothing is kept.
function either(fromNetwork, looked, good) {
  const late = within(looked, KEPT_LAST_MS);
  const answered = fromNetwork.then(
    async (response) => ((await good(response)) ? response : ((await late) ?? response)),
    async (error) => {
      const kept = await late;
      if (kept) return kept;
      throw error;
    },
  );
  return Promise.race([answered, late.then((kept) => kept ?? answered)]);
}

/// One that failed is asked for again with a time after its name (src/fetched.ts).
function asset(request) {
  return keptOrFetched(request, caches.match(request, { cacheName: CACHE, ignoreSearch: true }));
}

async function keptOrFetched(request, looked) {
  return (await within(looked, KEPT_WAIT_MS)) ?? either(fetch(request), looked, (response) => response.ok);
}

/// A file of the release before, for a tab still running it: from that
/// release's kept cache, else the network.
function earlier(request) {
  return keptOrFetched(request, caches.match(request, { ignoreSearch: true }));
}

// -- Pushes ----------------------------------------------------------------------
//
// A push carries no message: only `{t, k}`, the tag this device was woken by and
// what kind of thing arrived ("message", "mention", "all", "account" for a
// changed password, "sign-in", or "ending" where the tags it left soon end),
// padded to one size. The app keeps what each tag is of in the `moose-push`
// database (`PushTag`, src/shared/store/account.ts); the notification names that
// place, and opening it opens the app, which reads the message. One that isn't
// there is shown in plain words.

self.addEventListener("push", (event) => {
  event.waitUntil(showPush(event));
});

const AGENT = self.navigator?.userAgent ?? "";
/// Whether the browser lets a push show nothing while the app is looked at.
/// Safari doesn't: it ends the subscription after three of them.
const FORGIVES = !/AppleWebKit\//.test(AGENT) || /Chrom(e|ium)\/|Android/.test(AGENT);

/// Counts as having shown something: unheard, and put away at once.
async function showNothing() {
  const tag = "moose-open";
  await self.registration.showNotification("Something new arrived", { body: "It's in Moose, which is open.", tag, icon: "/icon-192.png", silent: true, data: null });
  for (const shown of await self.registration.getNotifications({ tag })) shown.close();
}

async function showPush(event) {
  /** @type {{ t?: string, k?: string }} */
  let wake = {};
  try {
    wake = event.data ? event.data.json() : {};
  } catch {
    // An unreadable push still says that something arrived.
  }
  const windows = await self.clients.matchAll({ type: "window" });
  // The app is open and looked at: it shows what arrived itself.
  if (windows.some((w) => w.visibilityState === "visible" && w.focused)) return FORGIVES ? undefined : showNothing();
  // Opened after a full disk, before the app has mended what that did, the
  // table would take the messages with it (src/disk.ts).
  const broken = await caches
    .has("disk")
    .then(async (marked) => marked && !(await caches.match("/well", { cacheName: "disk" })))
    .catch(() => false);
  const kept = broken ? async () => null : placeOf;
  const where = typeof wake.t === "string" ? await kept(wake.t) : null;
  const ofAccount = {
    account: ["Your password was changed", "Not you? Open Moose now."],
    "sign-in": ["New sign-in to your account", "Not you? Open Moose now."],
    ending: ["Notifications are about to stop here", "You haven't opened Moose for weeks. Open it to keep them coming."],
  };
  if (wake.k && Object.hasOwn(ofAccount, wake.k)) {
    // A tag each: neither the other's nor a message's may take its place.
    const [title, body] = ofAccount[wake.k];
    await self.registration.showNotification(title, {
      body,
      tag: `moose-${wake.k}`,
      icon: "/icon-192.png",
      badge: "/badge.png",
      data: null,
    });
    return;
  }
  const quiet = await kept("quiet");
  // The person has notifications say only that something came.
  const plain = broken || (await kept("plain"));
  const title = plain ? "Something new arrived" : wake.k === "mention" ? "You were mentioned" : "New message";
  // Locked, with message text off, the app keeps no name here.
  const body = where?.name && !plain ? `In ${where.name}` : "Open Moose to read it.";
  await self.registration.showNotification(title, {
    body,
    tag: where ? where.place : "moose",
    icon: "/icon-192.png",
    // Android keeps only its shape, for the bar at the top of the screen.
    badge: "/badge.png",
    // Muted for a time: listed, as a push must show something, but unheard.
    // So is everything while the account is at Do not disturb.
    // While the table can't be read, nobody can say whether it is.
    silent: broken || where?.until > Date.now() || quiet?.until === 0 || quiet?.until > Date.now(),
    data: where ? { place: where.place, conversation: where.conversation } : null,
  });
}

/// What the tag is of, as the app kept it, or null. Under "quiet":
/// until when nothing may sound (0: until changed). Under "plain", a row while
/// notifications may name nothing.
function placeOf(id) {
  return new Promise((resolve) => {
    const open = indexedDB.open("moose-push", 1);
    open.onupgradeneeded = () => open.result.createObjectStore("names", { keyPath: "id" });
    open.onerror = () => resolve(null);
    open.onsuccess = () => {
      const names = open.result.transaction("names");
      const read = names.objectStore("names").get(id);
      read.onsuccess = () => resolve(read.result ?? null);
      read.onerror = () => resolve(null);
      // Left open, it would keep an erased device's names from going.
      names.oncomplete = names.onabort = () => open.result.close();
    };
  });
}

self.addEventListener("notificationclick", (event) => {
  event.notification.close();
  event.waitUntil(openApp(event.notification.data));
});

/// Brings the app forward, at the place a notification names.
async function openApp(data) {
  const windows = await self.clients.matchAll({ type: "window", includeUncontrolled: true });
  const message = data ? { type: "open", place: data.place, conversation: data.conversation } : null;
  const tab = windows[0];
  if (tab) {
    await tab.focus();
    if (message) tab.postMessage(message);
    return;
  }
  // The app reads the place from its address once and takes it out
  // (notify.tsx, useOpenedFor).
  await self.clients.openWindow(
    data ? `/?open=${encodeURIComponent(data.place)}&c=${data.conversation ? 1 : 0}` : "/",
  );
}
