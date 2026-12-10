// Serve this in place of /wallet-sw.js during a wallet rollback.
self.addEventListener("install", event => {
    event.waitUntil(self.skipWaiting());
});

self.addEventListener("activate", event => {
    event.waitUntil((async () => {
        const names = await caches.keys();
        await Promise.all(names.filter(name => name.startsWith("lightning-goats-wallet-offline-"))
            .map(name => caches.delete(name)));
        await self.clients.claim();
        await self.registration.unregister();
    })());
});
