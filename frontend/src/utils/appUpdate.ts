import { ref } from 'vue'

export const APP_VERSION = __APP_VERSION__
export const APP_BUILD_ID = __APP_BUILD_ID__

export const hasUpdate = ref(false)
export const latestVersion = ref(APP_VERSION)
export const latestBuildId = ref(APP_BUILD_ID)
export const checkingUpdate = ref(false)
export const updatingApp = ref(false)

export interface UpdateCheckResult {
  hasUpdate: boolean
  serverVersion: string
  serverBuildId: string
}

export async function checkForAppUpdate(): Promise<UpdateCheckResult> {
  if (checkingUpdate.value) {
    return {
      hasUpdate: hasUpdate.value,
      serverVersion: latestVersion.value,
      serverBuildId: latestBuildId.value,
    }
  }
  checkingUpdate.value = true
  try {
    const resp = await fetch(`/api/healthz?t=${Date.now()}`, { cache: 'no-store' })
    if (!resp.ok) {
      throw new Error(`检查更新失败 (${resp.status})`)
    }
    const data = (await resp.json()) as { version?: string; build_id?: string }
    const serverVersion = data.version || APP_VERSION
    const serverBuildId = data.build_id || 'dev'
    latestVersion.value = serverVersion
    latestBuildId.value = serverBuildId

    const outdated =
      import.meta.env.PROD && serverBuildId !== 'dev' && serverBuildId !== APP_BUILD_ID
    hasUpdate.value = outdated

    if (typeof navigator !== 'undefined' && 'serviceWorker' in navigator) {
      navigator.serviceWorker
        .getRegistration()
        .then((reg) => reg?.update())
        .catch(() => {})
    }

    return { hasUpdate: outdated, serverVersion, serverBuildId }
  } finally {
    checkingUpdate.value = false
  }
}

export async function forceUpdateApp(): Promise<void> {
  updatingApp.value = true
  try {
    if (typeof navigator !== 'undefined' && 'serviceWorker' in navigator) {
      const regs = await navigator.serviceWorker.getRegistrations().catch(() => [])
      await Promise.all(regs.map((r) => r.unregister().catch(() => false)))
    }
    if (typeof caches !== 'undefined') {
      const keys = await caches.keys().catch(() => [])
      await Promise.all(keys.map((k) => caches.delete(k).catch(() => false)))
    }
  } finally {
    const url = new URL(window.location.href)
    url.searchParams.set('_v', String(Date.now()))
    window.location.replace(url.toString())
  }
}
