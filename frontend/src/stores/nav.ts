import { defineStore } from 'pinia'
import { computed, ref } from 'vue'
import type { Component } from 'vue'
import {
  Activity,
  CalendarClock,
  Mail,
  Paperclip,
  Send,
  Settings,
  Sparkles,
  Users,
} from 'lucide-vue-next'
import { api } from '@/api/client'

export type NavTabKey =
  | 'mail'
  | 'todo'
  | 'contacts'
  | 'campaigns'
  | 'tracking'
  | 'ai'
  | 'attachments'
  | 'settings'

export interface NavItem {
  key: NavTabKey
  to: string
  label: string
  icon: Component
  required?: boolean
}

export const NAV_ITEMS: NavItem[] = [
  { key: 'mail', to: '/mail', label: '邮箱', icon: Mail, required: true },
  { key: 'todo', to: '/todo', label: '待办', icon: CalendarClock },
  { key: 'contacts', to: '/contacts', label: '客户', icon: Users },
  { key: 'campaigns', to: '/campaigns', label: '群发', icon: Send },
  { key: 'tracking', to: '/tracking', label: '追踪', icon: Activity },
  { key: 'ai', to: '/ai', label: 'AI', icon: Sparkles },
  { key: 'attachments', to: '/attachments', label: '附件', icon: Paperclip },
  { key: 'settings', to: '/settings', label: '设置', icon: Settings, required: true },
]

export const DEFAULT_NAV_TABS: NavTabKey[] = [
  'mail',
  'todo',
  'contacts',
  'campaigns',
  'tracking',
  'ai',
  'attachments',
  'settings',
]
export const MIN_NAV_TABS = 2
export const MAX_NAV_TABS = 8

const STORAGE_KEY = 'rustmail_mobile_tabs'
const NAV_MAP = new Map<NavTabKey, NavItem>(NAV_ITEMS.map((item) => [item.key, item]))

function sanitizeNavTabs(raw: unknown): NavTabKey[] {
  const input = Array.isArray(raw) ? raw : []
  const out: NavTabKey[] = []
  for (const v of input) {
    if (typeof v === 'string' && NAV_MAP.has(v as NavTabKey)) {
      const key = v as NavTabKey
      if (!out.includes(key)) out.push(key)
    }
  }
  if (!out.length) return [...DEFAULT_NAV_TABS]
  if (!out.includes('mail')) out.unshift('mail')
  if (!out.includes('settings')) out.push('settings')
  while (out.length > MAX_NAV_TABS) {
    const idx = out.findIndex((k) => k !== 'mail' && k !== 'settings')
    if (idx === -1) break
    out.splice(idx, 1)
  }
  return out
}

function loadLocalTabs(): NavTabKey[] {
  try {
    const raw = localStorage.getItem(STORAGE_KEY)
    if (!raw) return [...DEFAULT_NAV_TABS]
    return sanitizeNavTabs(JSON.parse(raw))
  } catch {
    return [...DEFAULT_NAV_TABS]
  }
}

export const useNavStore = defineStore('nav', () => {
  const tabKeys = ref<NavTabKey[]>(loadLocalTabs())

  const visibleNavItems = computed(() =>
    tabKeys.value.map((k) => NAV_MAP.get(k)!).filter(Boolean),
  )
  const hiddenNavItems = computed(() =>
    NAV_ITEMS.filter((item) => !tabKeys.value.includes(item.key)),
  )

  function applyLocal(keys: NavTabKey[]) {
    tabKeys.value = keys
    localStorage.setItem(STORAGE_KEY, JSON.stringify(keys))
  }

  function applyFromServer(tabs?: string[] | null) {
    if (Array.isArray(tabs) && tabs.length >= MIN_NAV_TABS) {
      applyLocal(sanitizeNavTabs(tabs))
    }
  }

  async function hydrateFromServer() {
    const res = await api.get<{ mobile_tabs?: string[] | null }>('/api/settings')
    applyFromServer(res.mobile_tabs)
  }

  async function saveNavTabs(next: NavTabKey[]) {
    const prev = [...tabKeys.value]
    const clean = sanitizeNavTabs(next)
    applyLocal(clean)
    try {
      await api.put('/api/settings', { mobile_tabs: clean })
    } catch (e) {
      applyLocal(prev)
      throw e
    }
  }

  async function addTab(key: NavTabKey) {
    if (tabKeys.value.includes(key) || tabKeys.value.length >= MAX_NAV_TABS) return
    const next = [...tabKeys.value]
    const settingsIdx = next.indexOf('settings')
    if (settingsIdx >= 0) next.splice(settingsIdx, 0, key)
    else next.push(key)
    await saveNavTabs(next)
  }

  async function removeTab(key: NavTabKey) {
    if (key === 'mail' || key === 'settings' || tabKeys.value.length <= MIN_NAV_TABS) return
    await saveNavTabs(tabKeys.value.filter((k) => k !== key))
  }

  async function moveTab(key: NavTabKey, delta: -1 | 1) {
    const idx = tabKeys.value.indexOf(key)
    const target = idx + delta
    if (idx < 0 || target < 0 || target >= tabKeys.value.length) return
    const next = [...tabKeys.value]
    ;[next[idx], next[target]] = [next[target], next[idx]]
    await saveNavTabs(next)
  }

  async function resetNavTabs() {
    await saveNavTabs([...DEFAULT_NAV_TABS])
  }

  return {
    tabKeys,
    visibleNavItems,
    hiddenNavItems,
    applyFromServer,
    hydrateFromServer,
    saveNavTabs,
    addTab,
    removeTab,
    moveTab,
    resetNavTabs,
  }
})
