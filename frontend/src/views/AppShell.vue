<script setup lang="ts">
import { useAuthStore } from '@/stores/auth'
import { useMailStore } from '@/stores/mail'
import { useNavStore } from '@/stores/nav'
import { useToastStore } from '@/stores/toast'
import { onMounted, onUnmounted } from 'vue'
import NavRail from '@/components/molecules/NavRail.vue'

const auth = useAuthStore()
const mail = useMailStore()
const nav = useNavStore()
const toast = useToastStore()

let sse: EventSource | null = null

onMounted(async () => {
  await Promise.all([
    mail.loadBootstrap().catch((e) => toast.error(e.message)),
    nav.hydrateFromServer().catch(() => {}),
  ])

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
})

onUnmounted(() => {
  sse?.close()
  sse = null
})
</script>

<template>
  <div v-if="auth.authenticated" class="h-full flex bg-surface-0 text-ink-primary overflow-hidden">
    <NavRail />
    <main class="flex-1 min-w-0 h-full pb-[calc(3.5rem+env(safe-area-inset-bottom))] md:pb-0 overflow-hidden">
      <RouterView />
    </main>
  </div>
</template>
