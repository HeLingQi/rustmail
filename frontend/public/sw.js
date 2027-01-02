const CACHE_NAME = 'rustmail-shell-v3'
const MAX_ASSET_CACHE_ENTRIES = 24
const PRECACHE_URLS = [
  '/manifest.webmanifest',
  '/favicon.svg',
  '/icons/icon-192.png',
  '/icons/icon-512.png',
  '/icons/apple-touch-icon.png',
]

const BYPASS_PREFIXES = ['/api/', '/o/', '/c/', '/mcp', '/privacy', '/terms', '/version.json']

const OFFLINE_HTML = `<!doctype html>
<html lang="zh-CN">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">
  <title>RustMail — 离线</title>
  <style>
    html,body{margin:0;height:100%;display:flex;align-items:center;justify-content:center;background:#f4f6f9;color:#182231;font-family:-apple-system,BlinkMacSystemFont,'PingFang SC','Noto Sans CJK SC',sans-serif}
    main{max-width:340px;padding:28px;margin:16px;background:#fff;border:1px solid #e2e8f0;border-radius:12px;text-align:center}
    h1{font-size:18px;margin:0 0 8px}
    p{font-size:13px;color:#64748b;margin:0 0 18px;line-height:1.6}
    a{display:inline-block;padding:9px 18px;background:#1d6feb;color:#fff;text-decoration:none;border-radius:8px;font-size:14px;font-weight:500}
  </style>
</head>
<body>
  <main>
    <h1>当前处于离线状态</h1>
    <p>无法连接到 RustMail 服务器，请检查网络后重试。</p>
    <a href="/mail">重新连接</a>
  </main>
</body>
</html>`

self.addEventListener('install', (event) => {
  event.waitUntil(
    caches
      .open(CACHE_NAME)
      .then((cache) => cache.addAll(PRECACHE_URLS))
      .then(() => self.skipWaiting()),
  )
})

self.addEventListener('activate', (event) => {
  event.waitUntil(
    caches
      .keys()
      .then((keys) =>
        Promise.all(
          keys
            .filter((k) => k.startsWith('rustmail-shell-') && k !== CACHE_NAME)
            .map((k) => caches.delete(k)),
        ),
      )
      .then(() => self.clients.claim()),
  )
})

self.addEventListener('fetch', (event) => {
  const req = event.request
  if (req.method !== 'GET') return

  const url = new URL(req.url)
  if (url.origin !== self.location.origin) return

  const path = url.pathname
  if (path === '/sw.js' || BYPASS_PREFIXES.some((p) => path === p || path.startsWith(p))) {
    return
  }

  // Hashed static assets and icons: cache-first.
  if (path.startsWith('/assets/') || path.startsWith('/icons/')) {
    let finishCache = () => {}
    event.waitUntil(
      new Promise((resolve) => {
        finishCache = resolve
      }),
    )
    event.respondWith(
      caches
        .match(req)
        .then((cached) => {
          if (cached) {
            finishCache()
            return cached
          }
          return fetch(req).then((resp) => {
            if (resp && resp.status === 200) {
              const copy = resp.clone()
              caches
                .open(CACHE_NAME)
                .then(async (cache) => {
                  await cache.put(req, copy)
                  if (path.startsWith('/assets/')) {
                    const keys = await cache.keys()
                    const assetKeys = keys.filter((k) =>
                      new URL(k.url).pathname.startsWith('/assets/'),
                    )
                    if (assetKeys.length > MAX_ASSET_CACHE_ENTRIES) {
                      await Promise.all(
                        assetKeys
                          .slice(0, assetKeys.length - MAX_ASSET_CACHE_ENTRIES)
                          .map((k) => cache.delete(k)),
                      )
                    }
                  }
                })
                .catch(() => {})
                .finally(finishCache)
            } else {
              finishCache()
            }
            return resp
          })
        })
        .catch((err) => {
          finishCache()
          throw err
        }),
    )
    return
  }

  // Navigation requests: stale-while-revalidate App Shell (force-update URLs bypass cache).
  if (req.mode === 'navigate') {
    let finishUpdate = () => {}
    event.waitUntil(
      new Promise((resolve) => {
        finishUpdate = resolve
      }),
    )
    if (url.searchParams.has('_v')) {
      event.respondWith(
        fetch(req, { cache: 'no-store' })
          .then(async (resp) => {
            if (resp && resp.status === 200) {
              const cache = await caches.open(CACHE_NAME)
              await cache.put('/mail', resp.clone())
            }
            return resp
          })
          .catch(async () => {
            const cached = (await caches.match(req)) || (await caches.match('/mail'))
            if (cached) return cached
            return new Response(OFFLINE_HTML, {
              status: 503,
              headers: { 'Content-Type': 'text/html; charset=utf-8' },
            })
          })
          .finally(finishUpdate),
      )
      return
    }
    event.respondWith(
      caches
        .open(CACHE_NAME)
        .then(async (cache) => {
          const cached = (await cache.match('/mail')) || (await cache.match(req))
          const networkUpdate = fetch('/mail', { cache: 'no-store' })
            .then((resp) => {
              if (resp && resp.status === 200) {
                return cache.put('/mail', resp.clone()).then(() => resp)
              }
              return resp
            })
            .catch(() => null)
            .finally(finishUpdate)
          if (cached) {
            return cached
          }
          const net = await networkUpdate
          if (net) return net
          return new Response(OFFLINE_HTML, {
            status: 503,
            headers: { 'Content-Type': 'text/html; charset=utf-8' },
          })
        })
        .catch((err) => {
          finishUpdate()
          throw err
        }),
    )
  }
})
