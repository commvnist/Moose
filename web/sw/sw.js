// The app's service worker, so the app opens at its origin with no
// network. The build fills in RELEASE and ASSETS (vite.config.ts).
//
// The page (HTML) is fetched from the network first and taken from the
// cache only when the network fails or takes over 3 seconds, so an open
// with the server up runs its current release. Files under /assets/ carry
// a hash in their names, so a cached copy is always right. Nothing else
// (the API, the gateway, the relay) passes through here.

const RELEASE = __RELEASE__;
const ASSETS = __ASSETS__;
const CACHE = `comvoip-${RELEASE}`;
const PAGE = "/";
const PAGE_WAIT_MS = 3000;

self.addEventListener("install", (event) => {
  event.waitUntil(
    (async () => {
      const cache = await caches.open(CACHE);
      await cache.addAll([PAGE, "/favicon.svg", ...ASSETS.map((a) => `/${a}`)]);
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

/// The page from the network, kept for later; the kept page when the
/// network fails or is slow. A path that isn't the app (`/healthz`, say)
/// passes through as the server answers it.
async function page(event) {
  const cache = await caches.open(CACHE);
  const fromNetwork = fetch(event.request).then(async (response) => {
    if (response.ok && (response.headers.get("content-type") ?? "").startsWith("text/html")) {
      await cache.put(PAGE, response.clone());
    }
    return response;
  });
  // The network's answer keeps landing in the cache after a fallback.
  event.waitUntil(fromNetwork.catch(() => undefined));
  const late = new Promise((resolve) => setTimeout(() => resolve(null), PAGE_WAIT_MS));
  const first = await Promise.race([fromNetwork.catch(() => null), late]);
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
