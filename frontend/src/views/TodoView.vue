<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { api } from '@/api/client'
import { useToastStore } from '@/stores/toast'
import AppButton from '@/components/atoms/AppButton.vue'
import AppBadge from '@/components/atoms/AppBadge.vue'
import AppEmptyState from '@/components/atoms/AppEmptyState.vue'
import { formatDateTime } from '@/utils/format'
import type { MessageSummary, ScheduledSend } from '@/types'

const toast = useToastStore()
const flagged = ref<MessageSummary[]>([])
const unread = ref<MessageSummary[]>([])
const scheduled = ref<ScheduledSend[]>([])

async function load() {
  const [fRes, uRes, sRes] = await Promise.all([
    api.get<{ items: MessageSummary[] }>('/api/messages?flagged=true&page_size=50'),
    api.get<{ items: MessageSummary[] }>('/api/messages?saved_search_id=today_unread&page_size=50'),
    api.get<{ items: ScheduledSend[] }>('/api/scheduled-sends'),
  ])
  flagged.value = fRes.items
  unread.value = uRes.items
  scheduled.value = sRes.items
}

async function cancelSched(id: string) {
  await api.del(`/api/scheduled-sends/${id}`)
  toast.success('已取消定时发送')
  load()
}

onMounted(load)
</script>

<template>
  <div class="h-full overflow-y-auto p-6 space-y-5">
    <div class="flex items-center justify-between">
      <h1 class="text-lg font-semibold">待办中心</h1>
      <AppButton size="sm" @click="load">刷新</AppButton>
    </div>

    <div class="grid grid-cols-1 lg:grid-cols-3 gap-4">
      <div class="bg-surface-1 rounded-outer hairline p-4 space-y-3">
        <div class="flex items-center justify-between">
          <h2 class="text-sm font-semibold">旗标待办</h2>
          <AppBadge tone="amber">{{ flagged.length }}</AppBadge>
        </div>
        <AppEmptyState v-if="!flagged.length" title="暂无旗标邮件" />
        <div v-for="m in flagged" :key="m.id" class="p-3 rounded-inner bg-surface-2 hairline text-xs space-y-1">
          <div class="font-medium truncate">{{ m.subject }}</div>
          <div class="text-ink-muted flex justify-between">
            <span class="truncate">{{ m.from_name || m.from_addr }}</span>
            <span class="tabular-nums shrink-0">{{ formatDateTime(m.sent_at) }}</span>
          </div>
        </div>
      </div>

      <div class="bg-surface-1 rounded-outer hairline p-4 space-y-3">
        <div class="flex items-center justify-between">
          <h2 class="text-sm font-semibold">今天未读</h2>
          <AppBadge tone="blue">{{ unread.length }}</AppBadge>
        </div>
        <AppEmptyState v-if="!unread.length" title="今日未读已清零" />
        <div v-for="m in unread" :key="m.id" class="p-3 rounded-inner bg-surface-2 hairline text-xs space-y-1">
          <div class="font-medium truncate">{{ m.subject }}</div>
          <div class="text-ink-muted flex justify-between">
            <span class="truncate">{{ m.from_name || m.from_addr }}</span>
            <span class="tabular-nums shrink-0">{{ formatDateTime(m.sent_at) }}</span>
          </div>
        </div>
      </div>

      <div class="bg-surface-1 rounded-outer hairline p-4 space-y-3">
        <div class="flex items-center justify-between">
          <h2 class="text-sm font-semibold">待定时发送</h2>
          <AppBadge tone="green">{{ scheduled.length }}</AppBadge>
        </div>
        <AppEmptyState v-if="!scheduled.length" title="暂无定时任务" />
        <div v-for="s in scheduled" :key="s.id" class="p-3 rounded-inner bg-surface-2 hairline text-xs space-y-2">
          <div class="font-medium truncate">{{ s.draft.subject || '(无主题)' }}</div>
          <div class="text-ink-muted tabular-nums">计划发送：{{ formatDateTime(s.send_at) }}</div>
          <AppButton size="sm" variant="ghost" @click="cancelSched(s.id)">取消发送</AppButton>
        </div>
      </div>
    </div>
  </div>
</template>
