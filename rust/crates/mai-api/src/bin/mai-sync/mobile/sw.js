const cacheName = "mai-mobile-v1";
const shell = ["/","/app.css","/app.js","/local.js","/manifest.webmanifest","/icon.svg"];
self.addEventListener("install",event=>event.waitUntil(caches.open(cacheName).then(cache=>cache.addAll(shell))));
self.addEventListener("activate",event=>event.waitUntil(self.clients.claim()));
self.addEventListener("fetch",event=>{
  const url = new URL(event.request.url);
  if (event.request.method==="GET" && url.origin===location.origin && !url.search && shell.includes(url.pathname)) {
    event.respondWith(fetch(event.request).catch(async()=> (await caches.open(cacheName)).match(url.pathname)));
  }
});
