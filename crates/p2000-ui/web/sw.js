// Service worker voor de P2000-PWA: push-notificaties, klikken op een notificatie, en een lichte
// offline-cache van de appshell (network-first, zodat een nieuwe versie altijd binnenkomt zolang je online bent).
const CACHE = 'p2000-v2';
const SHELL = ['/', '/app/', '/app/index.html', '/manifest.json', '/icon-192.png', '/p2000-ui.js', '/p2000-ui_bg.wasm'];

self.addEventListener('install', (e) => {
  self.skipWaiting();
  e.waitUntil(caches.open(CACHE).then((c) => c.addAll(SHELL).catch(() => {})));
});

self.addEventListener('activate', (e) => {
  e.waitUntil(
    caches.keys()
      .then((ks) => Promise.all(ks.filter((k) => k !== CACHE).map((k) => caches.delete(k))))
      .then(() => self.clients.claim())
  );
});

// API en WebSocket nooit cachen; statische bestanden network-first met cache als offline-terugval.
self.addEventListener('fetch', (e) => {
  const url = new URL(e.request.url);
  if (e.request.method !== 'GET') return;
  if (url.origin !== location.origin) return;
  if (url.pathname.startsWith('/api') || url.pathname.startsWith('/melding') || url.pathname.startsWith('/incident')) return;
  if (url.pathname.startsWith('/android')) return; // APK niet in de cache
  e.respondWith(
    fetch(e.request)
      .then((res) => {
        if (res && res.ok) { const copy = res.clone(); caches.open(CACHE).then((c) => c.put(e.request, copy)); }
        return res;
      })
      .catch(() => caches.match(e.request).then((hit) => hit || caches.match('/index.html')))
  );
});

self.addEventListener('push', (e) => {
  let d = { titel: 'P2000', tekst: '', url: '/' };
  try { d = e.data.json(); } catch (_) { try { d.tekst = e.data.text(); } catch (_) {} }
  e.waitUntil(self.registration.showNotification(d.titel || 'P2000', {
    body: d.tekst || '',
    icon: '/icon-192.png',
    badge: '/icon-192.png',
    tag: d.url || 'p2000',
    renotify: true,
    data: { url: d.url || '/' },
    vibrate: [80, 40, 80],
  }));
});

self.addEventListener('notificationclick', (e) => {
  e.notification.close();
  const url = (e.notification.data && e.notification.data.url) || '/';
  e.waitUntil(
    clients.matchAll({ type: 'window', includeUncontrolled: true }).then((cs) => {
      for (const c of cs) { if ('focus' in c) { c.navigate(url); return c.focus(); } }
      return clients.openWindow(url);
    })
  );
});
