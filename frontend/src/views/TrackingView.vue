<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { api } from '@/api/client'
import AppButton from '@/components/atoms/AppButton.vue'
import AppBadge from '@/components/atoms/AppBadge.vue'
import AppEmptyState from '@/components/atoms/AppEmptyState.vue'
import { formatDateTime, trackStatusLabel } from '@/utils/format'
import type { MessageSummary, TrackEvent } from '@/types'

const messages = ref<MessageSummary[]>([])
const events = ref<TrackEvent[]>([])

async function load() {
  const [mRes, eRes] = await Promise.all([
    api.get<{ items: MessageSummary[] }>('/api/tracking/messages?limit=100'),
    api.get<{ events: TrackEvent[] }>('/api/tracking/events?limit=100'),
  ])
  messages.value = mRes.items
  events.value = eRes.events
}

onMounted(load)
</script>

<template>
  <div class="h-full overflow-y-auto p-6 space-y-5">
    <div class="flex items-center justify-between">
      <h1 class="text-lg font-semibold">邮件追踪中心</h1>
      <AppButton size="sm" @click="load">刷新</AppButton>
    </div>

    <div class="grid grid-cols-1 lg:grid-cols-2 gap-4">
      <div class="bg-surface-1 rounded-outer hairline p-4 space-y-3">
        <h2 class="text-sm font-semibold">已追踪邮件</h2>
        <AppEmptyState v-if="!messages.length" title="暂无追踪记录" />
        <div v-for="m in messages" :key="m.id" class="p-3 rounded-inner bg-surface-2 hairline flex items-center justify-between gap-2 text-xs">
          <div class="min-w-0">
            <div class="font-medium truncate">{{ m.subject }}</div>
            <div class="text-ink-muted truncate">发往：{{ m.to_addrs.join(', ') }}</div>
          </div>
          <AppBadge tone="green">{{ trackStatusLabel(m.track_status) || '已发' }}</AppBadge>
        </div>
      </div>

      <div class="bg-surface-1 rounded-outer hairline p-4 space-y-3">
        <h2 class="text-sm font-semibold">实时追踪事件流</h2>
        <AppEmptyState v-if="!events.length" title="暂无打开或点击事件" />
        <div v-for="ev in events" :key="ev.id" class="p-3 rounded-inner bg-surface-2 hairline flex items-start justify-between gap-2 text-xs">
          <div>
            <div class="font-medium">
              {{ ev.kind }}
              <span v-if="ev.is_privacy_proxy" class="text-amber-600">（隐私代理）</span>
            </div>
            <div class="text-ink-muted mt-0.5">{{ ev.detail || ev.user_agent || ev.track_id }}</div>
          </div>
          <div class="text-right text-ink-muted tabular-nums shrink-0">
            <div>{{ formatDateTime(ev.occurred_at) }}</div>
            <div v-if="ev.ip">{{ ev.ip }}</div>
          </div>
        </div>
      </div>
    </div>
  </div>
</template>
