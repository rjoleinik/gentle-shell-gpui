// Caches the app shell only, so the installed app opens without the host.
// Everything under api/ goes straight to the network and is never stored.
const CACHE = 'gentle-shell-shell-v6';
const SHELL = ['./', 'app.js', 'dom.js', 'rich.js', 'surfaces.js', 'app.css', 'manifest.webmanifest', 'icon.svg', 'icon-192.png', 'badge.png'];
const scope = new URL('./', self.location.href);
const shellUrls = new Set(SHELL.map((path) => new URL(path, scope).href));
const apiPath = new URL('api/', scope).pathname;
// How long the network gets before a cached shell file answers instead.
const NETWORK_TIMEOUT = 4000;

self.addEventListener('install', (event) => {
  event.waitUntil(
    caches
      .open(CACHE)
      .then((cache) => cache.addAll(SHELL.map((path) => new Request(new URL(path, scope), { cache: 'reload' }))))
      .then(() => self.skipWaiting()),
  );
});

self.addEventListener('activate', (event) => {
  event.waitUntil(
    caches
      .keys()
      .then((keys) => Promise.all(keys.filter((key) => key !== CACHE).map((key) => caches.delete(key))))
      .then(() => self.clients.claim()),
  );
});

self.addEventListener('fetch', (event) => {
  const request = event.request;
  if (request.method !== 'GET') return;
  const url = new URL(request.url);
  if (url.origin !== scope.origin || url.pathname.startsWith(apiPath)) return;
  url.search = '';
  url.hash = '';
  // Only the shell files themselves; any other page goes to the network.
  const key = url.href;
  if (!shellUrls.has(key)) return;
  event.respondWith(networkFirst(request, key));
});

// Network first, so a new server version reaches the phone on the next open;
// the cached copy when the host can't be reached or takes too long.
function networkFirst(request, key) {
  return new Promise((resolve) => {
    let settled = false;
    const answer = (response) => {
      if (settled || !response) return;
      settled = true;
      clearTimeout(timer);
      resolve(response);
    };
    const timer = setTimeout(() => caches.match(key).then(answer), NETWORK_TIMEOUT);
    fetch(request)
      .then((response) => {
        if (response.ok) {
          const copy = response.clone();
          caches.open(CACHE).then((cache) => cache.put(key, copy));
        }
        answer(response);
      })
      .catch(() => caches.match(key).then((cached) => answer(cached || Response.error())));
  });
}

// ---------------------------------------------------------------------------
// Notifications: the host pushes a session's title and state; a yes/no
// question comes with Approve and Deny, answered without opening the app.

const sessionUrl = (data) => new URL(`./#/s/${encodeURIComponent(data.machine)}/${encodeURIComponent(data.session)}`, scope).href;

self.addEventListener('push', (event) => {
  let data = {};
  try {
    data = event.data ? event.data.json() : {};
  } catch {
    data = { title: 'Gentle Shell', body: event.data?.text() || '' };
  }
  event.waitUntil((async () => {
    // Someone reading that session right now needs no notification.
    if (data.machine && data.session) {
      const windows = await self.clients.matchAll({ type: 'window', includeUncontrolled: true });
      const url = sessionUrl(data);
      if (windows.some((w) => w.focused && w.visibilityState === 'visible' && w.url === url)) return;
    }
    const tag = data.machine && data.session ? `${data.machine}\n${data.session}` : 'gentle-shell';
    await self.registration.showNotification(data.title || 'Gentle Shell', {
      body: data.body || '',
      tag,
      renotify: data.state === 'waiting',
      requireInteraction: data.state === 'waiting',
      icon: new URL('icon-192.png', scope).href,
      // Android draws the status bar icon from its alpha alone: a white
      // silhouette, never the SVG (a white square).
      badge: new URL('badge.png', scope).href,
      data,
      actions: data.confirm ? [{ action: 'approve', title: 'Approve' }, { action: 'deny', title: 'Deny' }] : [],
    });
  })());
});

self.addEventListener('notificationclick', (event) => {
  const data = event.notification.data || {};
  event.notification.close();
  if ((event.action === 'approve' || event.action === 'deny') && data.machine && data.session && data.question) {
    event.waitUntil((async () => {
      let failed = '';
      try {
        const response = await fetch(new URL('api/approve', scope), {
          method: 'POST',
          headers: { 'content-type': 'application/json' },
          body: JSON.stringify({ machine: data.machine, session: data.session, id: data.question, confirmed: event.action === 'approve' }),
        });
        const answer = await response.json().catch(() => ({}));
        if (!response.ok || answer.error) failed = answer.error || `${response.status}`;
      } catch {
        failed = 'the host could not be reached';
      }
      await self.registration.showNotification(data.title || 'Gentle Shell', {
        body: failed ? `Not answered: ${failed}. Open it to answer.` : event.action === 'approve' ? 'Approved' : 'Denied',
        tag: `${data.machine}\n${data.session}`,
        icon: new URL('icon-192.png', scope).href,
        badge: new URL('badge.png', scope).href,
        data: { ...data, confirm: false },
      });
    })());
    return;
  }
  // Open the session, in a window already open when there is one.
  const url = data.machine && data.session ? sessionUrl(data) : scope.href;
  event.waitUntil((async () => {
    const windows = await self.clients.matchAll({ type: 'window', includeUncontrolled: true });
    const open = windows.find((w) => new URL(w.url).origin === scope.origin);
    if (open) {
      await open.focus();
      return open.navigate(url).catch(() => open.postMessage({ open: url }));
    }
    return self.clients.openWindow(url);
  })());
});
