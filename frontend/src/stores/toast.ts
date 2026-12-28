import { defineStore } from 'pinia'
import { ref } from 'vue'

export interface ToastItem {
  id: number
  kind: 'info' | 'success' | 'error'
  message: string
}

export const useToastStore = defineStore('toast', () => {
  const items = ref<ToastItem[]>([])
  let seq = 1

  function push(message: string, kind: ToastItem['kind'] = 'info', durationMs = 2600) {
    const id = seq++
    items.value.push({ id, kind, message })
    window.setTimeout(() => {
      items.value = items.value.filter((i) => i.id !== id)
    }, durationMs)
  }

  return {
    items,
    info: (m: string) => push(m, 'info'),
    success: (m: string) => push(m, 'success'),
    error: (m: string) => push(m, 'error', 4200),
  }
})
