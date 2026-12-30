import { onMounted, onUnmounted } from 'vue'

const HISTORY_KEY = '__rustmailLayer'
let layerSeq = 0

export function useMobileBackHistory(onBack: () => void) {
  let activeToken: number | null = null

  function currentToken(): number | null {
    const val = window.history.state?.[HISTORY_KEY]
    return typeof val === 'number' ? val : null
  }

  function push() {
    if (window.innerWidth >= 768 || activeToken !== null) return
    const token = ++layerSeq
    activeToken = token
    window.history.pushState(
      { ...(window.history.state || {}), [HISTORY_KEY]: token },
      '',
      window.location.href,
    )
  }

  function pop() {
    const token = activeToken
    activeToken = null
    if (token !== null && currentToken() === token) {
      window.history.back()
    }
  }

  function onPopState() {
    if (activeToken !== null && currentToken() !== activeToken) {
      activeToken = null
      onBack()
    }
  }

  onMounted(() => window.addEventListener('popstate', onPopState))
  onUnmounted(() => {
    window.removeEventListener('popstate', onPopState)
    activeToken = null
  })

  return { push, pop }
}
