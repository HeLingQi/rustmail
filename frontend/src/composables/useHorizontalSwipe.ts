export interface HorizontalSwipeHandlers {
  canStart?: (dx: number, e: TouchEvent) => boolean
  onMove: (dx: number, e: TouchEvent) => void
  onEnd: (dx: number, vx: number) => void
  onCancel?: () => void
}

const DEAD_ZONE = 10
const EDGE_GUARD = 24
const FORM_TAGS = new Set(['INPUT', 'TEXTAREA', 'SELECT', 'OPTION'])

export function useHorizontalSwipe(handlers: HorizontalSwipeHandlers) {
  let tracking = false
  let lock: 'none' | 'x' | 'y' = 'none'
  let startX = 0
  let startY = 0
  let startTime = 0
  let lastDx = 0

  function reset() {
    tracking = false
    lock = 'none'
    lastDx = 0
  }

  function onTouchStart(e: TouchEvent) {
    if (e.touches.length !== 1) {
      reset()
      return
    }
    const target = e.target as HTMLElement | null
    if (target && FORM_TAGS.has(target.tagName)) {
      reset()
      return
    }
    const x = e.touches[0].clientX
    // Leave outer screen edges free so OS back gestures take priority on mobile.
    if (window.innerWidth < 768 && (x < EDGE_GUARD || x > window.innerWidth - EDGE_GUARD)) {
      reset()
      return
    }
    tracking = true
    lock = 'none'
    startX = x
    startY = e.touches[0].clientY
    startTime = Date.now()
    lastDx = 0
  }

  function onTouchMove(e: TouchEvent) {
    if (!tracking || e.touches.length !== 1) return
    const dx = e.touches[0].clientX - startX
    const dy = e.touches[0].clientY - startY

    if (lock === 'none') {
      if (Math.abs(dx) < DEAD_ZONE && Math.abs(dy) < DEAD_ZONE) return
      if (Math.abs(dx) > Math.abs(dy) * 1.25 && handlers.canStart?.(dx, e) !== false) {
        lock = 'x'
      } else {
        lock = 'y'
        tracking = false
        return
      }
    }

    if (lock !== 'x') return
    if (e.cancelable) e.preventDefault()
    const effectiveDx = dx - Math.sign(dx) * DEAD_ZONE
    lastDx = effectiveDx
    handlers.onMove(effectiveDx, e)
  }

  function onTouchEnd() {
    if (tracking && lock === 'x') {
      const elapsed = Math.max(1, Date.now() - startTime)
      const vx = lastDx / elapsed
      const finalDx = lastDx
      reset()
      handlers.onEnd(finalDx, vx)
      return
    }
    reset()
  }

  function onTouchCancel() {
    const wasLockedX = tracking && lock === 'x'
    reset()
    if (wasLockedX) handlers.onCancel?.()
  }

  return { onTouchStart, onTouchMove, onTouchEnd, onTouchCancel }
}
