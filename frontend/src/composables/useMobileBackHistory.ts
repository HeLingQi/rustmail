import { onMounted, onUnmounted } from 'vue'

const HISTORY_KEY = '__rustmailLayer'
let layerSeq = 0

export function useMobileBackHistory(onBack: () => void) {
  let activeToken: number | null = null
  let pendingPop = false
  let queuedPush = false
  let pendingPopTimer: ReturnType<typeof setTimeout> | null = null

  function clearPendingPop() {
    pendingPop = false
    if (pendingPopTimer !== null) {
      clearTimeout(pendingPopTimer)
      pendingPopTimer = null
    }
  }

  function currentToken(): number | null {
    const val = window.history.state?.[HISTORY_KEY]
    return typeof val === 'number' ? val : null
  }

  function doPush() {
    if (window.innerWidth >= 768 || activeToken !== null) return
    const token = ++layerSeq
    activeToken = token
    window.history.pushState(
      { ...(window.history.state || {}), [HISTORY_KEY]: token },
      '',
      window.location.href,
    )
  }

  function push() {
    if (window.innerWidth >= 768 || activeToken !== null) return
    if (pendingPop) {
      queuedPush = true
      return
    }
    doPush()
  }

  function pop() {
    queuedPush = false
    const token = activeToken
    activeToken = null
    if (token !== null && currentToken() === token) {
      pendingPop = true
      if (pendingPopTimer !== null) clearTimeout(pendingPopTimer)
      pendingPopTimer = setTimeout(() => {
        const shouldPush = queuedPush
        queuedPush = false
        clearPendingPop()
        if (shouldPush) doPush()
      }, 300)
      window.history.back()
    }
  }

  function onPopState() {
    if (pendingPop) {
      const shouldPush = queuedPush
      queuedPush = false
      clearPendingPop()
      if (shouldPush) doPush()
      return
    }
    if (activeToken !== null && currentToken() !== activeToken) {
      activeToken = null
      onBack()
    }
  }

  onMounted(() => window.addEventListener('popstate', onPopState))
  onUnmounted(() => {
    window.removeEventListener('popstate', onPopState)
    queuedPush = false
    clearPendingPop()
    activeToken = null
  })

  return { push, pop }
}
