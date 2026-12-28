<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { api } from '@/api/client'
import { useToastStore } from '@/stores/toast'
import AppButton from '@/components/atoms/AppButton.vue'
import AppBadge from '@/components/atoms/AppBadge.vue'
import AppInput from '@/components/atoms/AppInput.vue'
import AppEmptyState from '@/components/atoms/AppEmptyState.vue'
import { formatDateTime } from '@/utils/format'
import type { AiAuditLog, PendingAiApproval } from '@/types'

const toast = useToastStore()
const approvals = ref<PendingAiApproval[]>([])
const logs = ref<AiAuditLog[]>([])

const assistKind = ref('summarize')
const subject = ref('')
const body = ref('')
const output = ref('')
const running = ref(false)

async function load() {
  const [aRes, lRes] = await Promise.all([
    api.get<{ approvals: PendingAiApproval[] }>('/api/ai/approvals'),
    api.get<{ logs: AiAuditLog[] }>('/api/ai/audit-logs'),
  ])
  approvals.value = aRes.approvals
  logs.value = lRes.logs
}

async function runAssist() {
  running.value = true
  try {
    const res = await api.post<{ output: string; model_label: string }>('/api/ai/assist', {
      kind: assistKind.value,
      subject: subject.value,
      body: body.value,
    })
    output.value = `[${res.model_label}]\n${res.output}`
  } catch (e) {
    toast.error((e as Error).message)
  } finally {
    running.value = false
  }
}

async function approve(id: string) {
  try {
    await api.post(`/api/ai/approvals/${id}/approve`)
    toast.success('已批准并发送')
    load()
  } catch (e) {
    toast.error((e as Error).message)
  }
}

async function reject(id: string) {
  await api.post(`/api/ai/approvals/${id}/reject`)
  toast.info('已拒绝发送请求')
  load()
}

onMounted(load)
</script>

<template>
  <div class="h-full overflow-y-auto p-6 space-y-5">
    <h1 class="text-lg font-semibold">AI 助手与 MCP 审批门禁</h1>

    <div class="grid grid-cols-1 lg:grid-cols-2 gap-4">
      <div class="bg-surface-1 rounded-outer hairline p-4 space-y-3">
        <h2 class="text-sm font-semibold">内置 AI 写作助手</h2>
        <div class="flex gap-2">
          <select v-model="assistKind" class="h-9 px-3 rounded-inner text-sm bg-surface-1 hairline">
            <option value="summarize">要点摘要</option>
            <option value="reply">拟定回复</option>
            <option value="polish">语气润色</option>
            <option value="translate_en">翻译为英文</option>
          </select>
          <AppInput v-model="subject" placeholder="邮件主题（可选）" class="flex-1" />
        </div>
        <textarea
          v-model="body"
          rows="5"
          placeholder="粘贴邮件正文…"
          class="w-full p-3 rounded-inner text-sm bg-surface-1 hairline input-focus"
        />
        <AppButton variant="primary" :loading="running" @click="runAssist">执行 AI 处理</AppButton>
        <pre v-if="output" class="p-3 rounded-inner bg-surface-2 text-xs whitespace-pre-wrap font-sans leading-relaxed">{{ output }}</pre>
      </div>

      <div class="bg-surface-1 rounded-outer hairline p-4 space-y-3">
        <div class="flex items-center justify-between">
          <h2 class="text-sm font-semibold">外部 AI 发信人工审批队列</h2>
          <AppButton size="sm" @click="load">刷新</AppButton>
        </div>
        <AppEmptyState v-if="!approvals.length" title="暂无待审批发信请求" />
        <div v-for="a in approvals" :key="a.id" class="p-3 rounded-inner bg-surface-2 hairline text-xs space-y-2">
          <div class="flex items-center justify-between">
            <span class="font-semibold">{{ a.draft.subject }}</span>
            <AppBadge :tone="a.status === 'pending' ? 'amber' : a.status === 'sent' ? 'green' : 'neutral'">
              {{ a.status }}
            </AppBadge>
          </div>
          <p class="text-ink-muted">来源：{{ a.client_name }} · 收件人：{{ a.draft.to_addrs.map((x) => x[1]).join(', ') }}</p>
          <p class="text-ink-secondary line-clamp-3">{{ a.draft.text_body }}</p>
          <div v-if="a.status === 'pending'" class="flex gap-2">
            <AppButton size="sm" variant="primary" @click="approve(a.id)">批准并发送</AppButton>
            <AppButton size="sm" variant="danger" @click="reject(a.id)">拒绝</AppButton>
          </div>
        </div>
      </div>
    </div>

    <div class="bg-surface-1 rounded-outer hairline p-4 space-y-3">
      <h2 class="text-sm font-semibold">MCP 审计日志</h2>
      <AppEmptyState v-if="!logs.length" title="暂无审计日志" />
      <div v-else class="divide-y divide-[var(--border-hairline)] text-xs">
        <div v-for="l in logs" :key="l.id" class="py-2 flex items-center justify-between gap-3">
          <div class="min-w-0">
            <span class="font-medium">{{ l.client_name }}</span> · <code>{{ l.tool_name }}</code>
            <span class="text-ink-muted ml-2">{{ l.result_summary }}</span>
          </div>
          <span class="text-ink-muted tabular-nums shrink-0">{{ formatDateTime(l.created_at) }}</span>
        </div>
      </div>
    </div>
  </div>
</template>
