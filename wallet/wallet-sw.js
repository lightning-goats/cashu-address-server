const cacheName = "lightning-goats-wallet-offline-v1";
const offlinePage = "/wallet-offline.html";

self.addEventListener("install", event => {
    event.waitUntil((async () => {
        const request = new Request(offlinePage, {
            cache: "reload", credentials: "omit", redirect: "error",
        });
        const response = await fetch(request);
        if (!response.ok || !response.headers.get("Content-Type")?.startsWith("text/html")) {
            throw new Error("Wallet offline page unavailable");
        }
        const cache = await caches.open(cacheName);
        await cache.put(offlinePage, response);
    })());
});

self.addEventListener("activate", event => {
    event.waitUntil((async () => {
        const names = await caches.keys();
        await Promise.all(names.filter(name => name.startsWith("lightning-goats-wallet-offline-")
            && name !== cacheName).map(name => caches.delete(name)));
        await self.clients.claim();
    })());
});

self.addEventListener("fetch", event => {
    const request = event.request;
    const url = new URL(request.url);
    if (request.method !== "GET" || request.mode !== "navigate" ||
        url.origin !== self.location.origin || url.pathname !== "/") return;
    event.respondWith(fetch(request).catch(async () => {
        const cache = await caches.open(cacheName);
        return await cache.match(offlinePage) ?? Response.error();
    }));
});
