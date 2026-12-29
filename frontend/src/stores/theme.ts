import { defineStore } from 'pinia'
import { computed, ref } from 'vue'
import { api } from '@/api/client'

export type ThemeMode = 'light' | 'dark' | 'system'

const STORAGE_KEY = 'rustmail_theme'

export const useThemeStore = defineStore('theme', () => {
  const mode = ref<ThemeMode>((localStorage.getItem(STORAGE_KEY) as ThemeMode) || 'light')
  const systemDark = ref(
    typeof window !== 'undefined' && window.matchMedia('(prefers-color-scheme: dark)').matches,
  )

  const isDark = computed(() =>
    mode.value === 'dark' ? true : mode.value === 'light' ? false : systemDark.value,
  )

  function applyClass() {
    document.documentElement.classList.toggle('dark', isDark.value)
    document
      .querySelector('meta[name="theme-color"]')
      ?.setAttribute('content', isDark.value ? '#11161f' : '#f4f6f9')
  }

  function setMode(next: ThemeMode, persistServer = true) {
    mode.value = next
    localStorage.setItem(STORAGE_KEY, next)
    applyClass()
    if (persistServer) {
      api.put('/api/settings', { dark_theme: isDark.value }).catch(() => {})
    }
  }

  function init() {
    applyClass()
    const mq = window.matchMedia('(prefers-color-scheme: dark)')
    mq.addEventListener('change', (ev) => {
      systemDark.value = ev.matches
      if (mode.value === 'system') applyClass()
    })
  }

  return { mode, isDark, setMode, init }
})
