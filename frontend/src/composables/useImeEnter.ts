export function useImeEnter() {
  const isSafari =
    typeof navigator !== 'undefined' &&
    /^((?!chrome|android).)*safari/i.test(navigator.userAgent)
  let compositionEndedAt = 0

  function onCompositionEnd() {
    compositionEndedAt = Date.now()
  }

  function isSafeEnter(e: KeyboardEvent): boolean {
    if (e.key !== 'Enter' || e.shiftKey) return false
    if (e.isComposing || e.keyCode === 229) return false
    if (isSafari && Date.now() - compositionEndedAt < 500) return false
    return true
  }

  return { onCompositionEnd, isSafeEnter }
}
