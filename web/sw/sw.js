// The app's service worker, so the app opens at its origin with no
// network. The build fills in RELEASE and ASSETS (vite.config.ts).
//
// The page (HTML) is fetched from the network first and taken from the
// cache when the network fails, answers with a server error or takes over
// 3 seconds, so an open with the server up runs its current release.
// Files under /assets/ carry a hash in their names, so a cached copy is
// always right. Only page loads and files under /assets/ are answered
// here; API, gateway and relay requests pass by.

const RELEASE = __RELEASE__;
const ASSETS = __ASSETS__;
const CACHE = `comvoip-${RELEASE}`;
const PAGE = "/";
const PAGE_WAIT_MS = 3000;

self.addEventListener("install", (event) => {
  event.waitUntil(
    (async () => {
      const cache = await caches.open(CACHE);
      // The page kept must be this release's: one naming files this
      // release lacks (the server mid-release, say) fails the install, and
      // the worker before stays.
      const response = await fetch(PAGE, { cache: "no-store" });
      if (!response.ok) throw new Error(`the page answered ${response.status}`);
      const html = await response.clone().text();
      for (const [, name] of html.matchAll(/["'\/](assets\/[^"'\s>]+)/g)) {
        if (!ASSETS.includes(name)) throw new Error(`the page names ${name}, which this release doesn't have`);
      }
      await cache.addAll(["/favicon.svg", ...ASSETS.map((a) => `/${a}`)]);
      await cache.put(PAGE, response);
      await self.skipWaiting();
    })(),
  );
});

self.addEventListener("activate", (event) => {
  event.waitUntil(
    (async () => {
      for (const name of await caches.keys()) {
        if (name.startsWith("comvoip-") && name !== CACHE) await caches.delete(name);
      }
      await self.clients.claim();
    })(),
  );
});

/// Tells a page this release's assets, so it can tell whether the
/// release it runs is still current.
self.addEventListener("message", (event) => {
  if (event.data === "assets" && event.ports[0]) event.ports[0].postMessage(ASSETS);
});

self.addEventListener("fetch", (event) => {
  const request = event.request;
  if (request.method !== "GET") return;
  const url = new URL(request.url);
  if (url.origin !== self.location.origin) return;
  if (request.mode === "navigate") {
    event.respondWith(page(event));
  } else if (url.pathname.startsWith("/assets/") || url.pathname === "/favicon.svg") {
    event.respondWith(asset(request));
  }
});

/// The page from the network; this release's kept page when the network
/// fails, answers with a server error (a proxy's 502 while the server is
/// down, say) or is slow. A path that isn't the app (`/healthz`, say)
/// passes through as the server answers it. Only install keeps a page, so
/// the kept page is always this release's, whose files the cache holds: a
/// newer release's page would name files it doesn't.
async function page(event) {
  const cache = await caches.open(CACHE);
  const fromNetwork = fetch(event.request);
  const late = new Promise((resolve) => setTimeout(() => resolve(null), PAGE_WAIT_MS));
  const usable = fromNetwork.then((response) => (response.status >= 500 ? null : response)).catch(() => null);
  const first = await Promise.race([usable, late]);
  if (first) return first;
  const kept = await cache.match(PAGE);
  if (kept) return kept;
  // Nothing kept: wait for the network after all, and fail as it does.
  return fromNetwork;
}

async function asset(request) {
  const kept = await caches.match(request, { cacheName: CACHE });
  return kept ?? fetch(request);
}
