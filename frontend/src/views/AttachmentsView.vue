<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { api } from '@/api/client'
import AppInput from '@/components/atoms/AppInput.vue'
import AppButton from '@/components/atoms/AppButton.vue'
import AppEmptyState from '@/components/atoms/AppEmptyState.vue'
import { formatBytes, formatDateTime, middleTruncate } from '@/utils/format'
import type { AttachmentListItem } from '@/types'

const q = ref('')
const items = ref<AttachmentListItem[]>([])

async function load() {
  const res = await api.get<{ items: AttachmentListItem[] }>(
    `/api/attachments?q=${encodeURIComponent(q.value)}`,
  )
  items.value = res.items
}

onMounted(load)
</script>

<template>
  <div class="h-full overflow-y-auto p-6 space-y-4">
    <div class="flex items-center justify-between gap-3">
      <h1 class="text-lg font-semibold">附件中心</h1>
      <div class="flex gap-2">
        <AppInput v-model="q" placeholder="搜索文件名或主题…" class="w-60" @keyup.enter="load" />
        <AppButton @click="load">搜索</AppButton>
      </div>
    </div>
    <div class="bg-surface-1 rounded-outer hairline">
      <AppEmptyState v-if="!items.length" title="暂无匹配附件" />
      <table v-else class="w-full text-sm">
        <thead class="bg-surface-2 text-xs text-ink-muted hairline-b">
          <tr>
            <th class="text-left px-4 py-2.5">文件名</th>
            <th class="text-left px-4 py-2.5">所属邮件</th>
            <th class="text-left px-4 py-2.5">大小</th>
            <th class="text-left px-4 py-2.5">时间</th>
            <th class="text-right px-4 py-2.5">下载</th>
          </tr>
        </thead>
        <tbody class="divide-y divide-[var(--border-hairline)]">
          <tr v-for="item in items" :key="item.meta.id" class="hover:bg-surface-2">
            <td class="px-4 py-2.5 font-medium">{{ middleTruncate(item.meta.filename, 36) }}</td>
            <td class="px-4 py-2.5 text-ink-secondary truncate max-w-xs">{{ item.subject }}</td>
            <td class="px-4 py-2.5 text-ink-muted tabular-nums">{{ formatBytes(item.meta.size_bytes) }}</td>
            <td class="px-4 py-2.5 text-ink-muted tabular-nums">{{ formatDateTime(item.sent_at) }}</td>
            <td class="px-4 py-2.5 text-right">
              <a
                :href="`/api/attachments/${encodeURIComponent(item.meta.id)}/download`"
                class="text-xs text-accent hover:underline"
              >
                下载
              </a>
            </td>
          </tr>
        </tbody>
      </table>
    </div>
  </div>
</template>
