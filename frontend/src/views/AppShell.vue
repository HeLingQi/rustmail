<script setup lang="ts">
import { useAuthStore } from '@/stores/auth'
import { useMailStore } from '@/stores/mail'
import { useNavStore } from '@/stores/nav'
import { useToastStore } from '@/stores/toast'
import { checkForAppUpdate, forceUpdateApp, hasUpdate, updatingApp } from '@/utils/appUpdate'
import { computed, onMounted, onUnmounted, watch } from 'vue'
import NavRail from '@/components/molecules/NavRail.vue'

type BadgingNavigator = Navigator & {
  setAppBadge?: (count?: number) => Promise<void>
  clearAppBadge?: () => Promise<void>
}

const auth = useAuthStore()
const mail = useMailStore()
const nav = useNavStore()
const toast = useToastStore()

let sse: EventSource | null = null
let hiddenAt = 0
let lastResumeRefresh = 0

const totalInboxUnread = computed(() => {
  let sum = 0
  for (const folders of Object.values(mail.foldersByAccount)) {
    for (const f of folders) {
      if (f.role === 'inbox') sum += f.unread_count || 0
    }
  }
  return sum
})

watch(totalInboxUnread, (count) => {
  const bnav = navigator as BadgingNavigator
  if (count > 0 && typeof bnav.setAppBadge === 'function') {
    bnav.setAppBadge(count).catch(() => {})
  } else if (count === 0 && typeof bnav.clearAppBadge === 'function') {
    bnav.clearAppBadge().catch(() => {})
  }
})

function connectSse() {
  sse?.close()
  sse = new EventSource('/api/events')
  sse.onmessage = (ev) => {
    try {
      const data = JSON.parse(ev.data)
      if (data.type === 'sync_started') {
        mail.syncing = true
        mail.syncStatus = '正在同步邮件…'
      } else if (data.type === 'sync_progress') {
        mail.syncStatus = `正在同步 ${data.folder} (${data.fetched}/${data.total})`
      } else if (data.type === 'sync_finished') {
        mail.syncing = false
        mail.syncStatus = ''
        if (data.error) {
          toast.error(`同步失败：${data.error}`)
        } else if (data.new_messages > 0) {
          toast.success(`收到 ${data.new_messages} 封新邮件`)
          mail.refreshSideCounts()
          mail.loadMessages()
        }
      } else if (data.type === 'scheduled_sent') {
        toast[data.ok ? 'success' : 'error'](data.message)
        mail.refreshSideCounts()
      } else if (data.type === 'oauth_finished') {
        mail.lastOAuthResult = data
        toast[data.ok ? 'success' : 'error'](data.message)
      } else if (data.type === 'tracking_event') {
        if (mail.selectedMessageId) {
          mail.loadMessages()
        }
      }
    } catch {
      // Ignore keepalive or non-JSON frames.
    }
  }
}

function resumeSync(forceReconnect = false) {
  const now = Date.now()
  if (
    forceReconnect ||
    !sse ||
    sse.readyState === EventSource.CLOSED ||
    (hiddenAt > 0 && now - hiddenAt > 30_000)
  ) {
    connectSse()
  }
  hiddenAt = 0
  if (now - lastResumeRefresh >= 15_000) {
    lastResumeRefresh = now
    mail.refreshSideCounts().catch(() => {})
    if (mail.selectedIds.size === 0) {
      mail.loadMessages().catch(() => {})
    }
    checkForAppUpdate().catch(() => {})
  }
}

function onVisibilityChange() {
  if (document.visibilityState === 'hidden') {
    hiddenAt = Date.now()
  } else if (document.visibilityState === 'visible') {
    resumeSync(false)
  }
}

function onOnline() {
  resumeSync(true)
}

onMounted(async () => {
  await Promise.all([
    mail.loadBootstrap().catch((e) => toast.error(e.message)),
    nav.hydrateFromServer().catch(() => {}),
  ])
  lastResumeRefresh = Date.now()
  checkForAppUpdate().catch(() => {})
  connectSse()
  document.addEventListener('visibilitychange', onVisibilityChange)
  window.addEventListener('online', onOnline)
})

onUnmounted(() => {
  document.removeEventListener('visibilitychange', onVisibilityChange)
  window.removeEventListener('online', onOnline)
  sse?.close()
  sse = null
})
</script>

<template>
  <div v-if="auth.authenticated" class="h-full flex bg-surface-0 text-ink-primary overflow-hidden">
    <NavRail />
    <main class="flex-1 min-w-0 h-full flex flex-col pt-[env(safe-area-inset-top)] pb-[calc(3.5rem+env(safe-area-inset-bottom))] md:pt-0 md:pb-0 overflow-hidden">
      <Transition name="fade-up">
        <div
          v-if="hasUpdate"
          class="shrink-0 px-3 py-2 bg-accent text-white text-xs flex items-center justify-between gap-2"
        >
          <span class="truncate">发现 RustMail 新版本，点击立即刷新以加载最新功能。</span>
          <button
            type="button"
            :disabled="updatingApp"
            class="px-2.5 py-1 rounded-inner bg-white text-accent font-semibold shrink-0 active:scale-95 transition-transform disabled:opacity-60"
            @click="forceUpdateApp"
          >
            {{ updatingApp ? '更新中…' : '立即更新' }}
          </button>
        </div>
      </Transition>
      <div class="flex-1 min-h-0 overflow-hidden">
        <RouterView v-slot="{ Component }">
          <Transition name="route-fade" mode="out-in">
            <component :is="Component" />
          </Transition>
        </RouterView>
      </div>
    </main>
  </div>
</template>
