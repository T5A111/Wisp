importScripts('/imported.js');
const V = 'v1';
self.addEventListener('install', e => {
  if (V === 'v1') self.skipWaiting();
  e.waitUntil(caches.open('app-' + V).then(c => c.addAll(['/', '/data.json'])));
});
self.addEventListener('activate', e => e.waitUntil(clients.claim()));
self.addEventListener('message', e => {
  if (e.data === 'skip') return self.skipWaiting();
  if (e.data === 'clients') {
    e.waitUntil(clients.matchAll().then(l => e.source.postMessage([l.length, new URL(l[0].url).pathname, l[0].id === e.source.id, imported])));
  } else if (e.ports[0]) e.ports[0].postMessage('port ' + e.data);
  else e.source.postMessage('echo ' + e.data.a.get(1));
});
self.addEventListener('fetch', e => {
  const path = new URL(e.request.url).pathname;
  if (path === '/made') {
    e.respondWith(new Response('made by ' + V, {status: 201, headers: {'x-own': 'yes'}}));
  } else if (path === '/stream') {
    let n = 0;
    e.respondWith(new Response(new ReadableStream({
      pull(c) { if (n < 3) c.enqueue(new TextEncoder().encode('part' + n++)); else c.close(); }
    })));
  } else if (path === '/error') {
    e.respondWith(Response.error());
  } else if (path === '/slow') {
    e.respondWith(new Promise(a => setTimeout(() => a(new Response('late')), 300)));
  } else if (path !== '/pass') {
    e.respondWith(caches.match(e.request).then(r => r || fetch(e.request)));
  }
});
