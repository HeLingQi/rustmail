<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { api } from '@/api/client'
import { useMailStore } from '@/stores/mail'
import { useToastStore } from '@/stores/toast'
import AppButton from '@/components/atoms/AppButton.vue'
import AppBadge from '@/components/atoms/AppBadge.vue'
import AppInput from '@/components/atoms/AppInput.vue'
import AppModal from '@/components/atoms/AppModal.vue'
import AppEmptyState from '@/components/atoms/AppEmptyState.vue'
import type { Campaign, CampaignRecipient } from '@/types'

const mail = useMailStore()
const toast = useToastStore()

const campaigns = ref<Campaign[]>([])
const recipients = ref<CampaignRecipient[]>([])
const activeId = ref('')
const wizardOpen = ref(false)

const form = ref({
  name: '',
  account_id: '',
  mode: 'individual' as 'individual' | 'precision_dispatch',
  subject_template: '{您好|你好}，{{姓名}}',
  html_template: '<p>{{姓名}}，您好：</p><p>这是一封来自 RustMail 的个性化邮件。</p>',
  raw_text: '',
  email_column: '邮箱',
})
const dataset = ref<{ headers: string[]; rows: Record<string, string>[] }>({ headers: [], rows: [] })

async function load() {
  const res = await api.get<{ campaigns: Campaign[] }>('/api/campaigns')
  campaigns.value = res.campaigns
}

async function openCampaign(c: Campaign) {
  activeId.value = c.id
  const res = await api.get<{ recipients: CampaignRecipient[] }>(`/api/campaigns/${c.id}/recipients`)
  recipients.value = res.recipients
}

async function parseFromText() {
  const fd = new FormData()
  fd.append('text', form.value.raw_text)
  const res = await api.post<{
    headers: string[]
    rows: Record<string, string>[]
    detected_email_column: string | null
  }>('/api/campaigns/parse-dataset', fd)
  dataset.value = { headers: res.headers, rows: res.rows }
  if (res.detected_email_column) form.value.email_column = res.detected_email_column
  toast.success(`已解析 ${res.rows.length} 条记录`)
}

async function parseFromCrm() {
  const fd = new FormData()
  fd.append('from_crm', 'true')
  const res = await api.post<{
    headers: string[]
    rows: Record<string, string>[]
    detected_email_column: string | null
  }>('/api/campaigns/parse-dataset', fd)
  dataset.value = { headers: res.headers, rows: res.rows }
  if (res.detected_email_column) form.value.email_column = res.detected_email_column
  toast.success(`已从 CRM 载入 ${res.rows.length} 位联系人`)
}

async function parseFile(e: Event) {
  const file = (e.target as HTMLInputElement).files?.[0]
  if (!file) return
  const fd = new FormData()
  fd.append('file', file)
  try {
    const res = await api.post<{
      headers: string[]
      rows: Record<string, string>[]
      detected_email_column: string | null
    }>('/api/campaigns/parse-dataset', fd)
    dataset.value = { headers: res.headers, rows: res.rows }
    if (res.detected_email_column) form.value.email_column = res.detected_email_column
    toast.success(`表格解析完成：${res.rows.length} 行`)
  } catch (err) {
    toast.error((err as Error).message)
  }
}

async function createCampaign() {
  const accId = form.value.account_id || mail.accounts[0]?.id
  if (!accId) return toast.error('请先添加发件邮箱账号')
  if (!dataset.value.rows.length) return toast.error('请先导入收件人数据')
  try {
    await api.post('/api/campaigns', {
      account_id: accId,
      name: form.value.name || '新建群发任务',
      mode: form.value.mode,
      config: {
        subject_template: form.value.subject_template,
        html_template: form.value.html_template,
        text_template: '',
        sender_account_ids: [accId],
        column_mapping: {},
        attachment_column: null,
        enable_tracking: true,
      },
      headers: dataset.value.headers,
      rows: dataset.value.rows,
      email_column: form.value.email_column,
    })
    wizardOpen.value = false
    toast.success('群发任务已创建')
    await load()
  } catch (e) {
    toast.error((e as Error).message)
  }
}

async function start(id: string) {
  await api.post(`/api/campaigns/${id}/start`)
  toast.info('已启动群发任务')
  load()
}

async function pause(id: string) {
  await api.post(`/api/campaigns/${id}/pause`)
  toast.info('已请求暂停群发任务')
  load()
}

onMounted(load)
</script>

<template>
  <div class="h-full overflow-y-auto p-6 space-y-5">
    <div class="flex flex-wrap items-center justify-between gap-2">
      <h1 class="text-lg font-semibold">群发任务（单显 & 精准分发）</h1>
      <AppButton variant="primary" @click="wizardOpen = true">新建群发</AppButton>
    </div>

    <div class="grid grid-cols-1 lg:grid-cols-2 gap-4">
      <div class="space-y-3">
        <AppEmptyState v-if="!campaigns.length" title="暂无群发任务" />
        <div
          v-for="c in campaigns"
          :key="c.id"
          class="bg-surface-1 rounded-outer hairline p-4 space-y-3 cursor-pointer hover:border-accent"
          :class="activeId === c.id ? 'border-accent' : ''"
          @click="openCampaign(c)"
        >
          <div class="flex items-center justify-between gap-2">
            <div>
              <h2 class="text-sm font-semibold">{{ c.name }}</h2>
              <p class="text-xs text-ink-muted mt-0.5">
                {{ c.mode === 'precision_dispatch' ? '精准分发' : '群发单显' }} · 共 {{ c.stats.total }} 人
              </p>
            </div>
            <AppBadge :tone="c.status === 'completed' ? 'green' : c.status === 'running' ? 'blue' : 'neutral'">
              {{ c.status }}
            </AppBadge>
          </div>
          <div class="h-2 rounded-full bg-surface-3 overflow-hidden">
            <div
              class="h-full bg-accent transition-all"
              :style="{ width: `${c.stats.total ? (c.stats.sent / c.stats.total) * 100 : 0}%` }"
            />
          </div>
          <div class="flex flex-wrap items-center justify-between gap-2 text-xs text-ink-secondary tabular-nums">
            <span>已发 {{ c.stats.sent }} / 失败 {{ c.stats.failed }} / 待发 {{ c.stats.pending }}</span>
            <div class="flex gap-1.5" @click.stop>
              <AppButton size="sm" variant="primary" @click="start(c.id)">启动</AppButton>
              <AppButton size="sm" @click="pause(c.id)">暂停</AppButton>
            </div>
          </div>
        </div>
      </div>

      <div class="bg-surface-1 rounded-outer hairline p-4 space-y-3">
        <h2 class="text-sm font-semibold">收件人状态</h2>
        <AppEmptyState v-if="!recipients.length" title="选择左侧任务查看收件人明细" />
        <div v-else class="divide-y divide-[var(--border-hairline)] text-xs">
          <div v-for="r in recipients" :key="r.id" class="py-2 flex items-center justify-between gap-2">
            <div class="min-w-0">
              <div class="font-medium truncate">{{ r.email }}</div>
              <div v-if="r.last_error" class="text-red-500 truncate">{{ r.last_error }}</div>
            </div>
            <AppBadge :tone="r.status === 'sent' ? 'green' : r.status === 'failed' ? 'red' : 'neutral'">
              {{ r.status }}
            </AppBadge>
          </div>
        </div>
      </div>
    </div>

    <AppModal :open="wizardOpen" title="新建群发任务" width="lg" @close="wizardOpen = false">
      <div class="space-y-3">
        <AppInput v-model="form.name" placeholder="任务名称（如：2026 春季客户邀约）" />
        <div class="flex gap-2">
          <select v-model="form.mode" class="h-9 px-3 rounded-inner text-sm bg-surface-1 hairline">
            <option value="individual">群发单显</option>
            <option value="precision_dispatch">精准分发</option>
          </select>
          <select v-model="form.account_id" class="h-9 px-3 rounded-inner text-sm bg-surface-1 hairline flex-1">
            <option v-for="a in mail.accounts" :key="a.id" :value="a.id">{{ a.name }} ({{ a.email }})</option>
          </select>
        </div>
        <AppInput v-model="form.subject_template" placeholder="主题模板（支持 {{变量}} 与 {a|b}）" />
        <textarea
          v-model="form.html_template"
          rows="4"
          class="w-full p-3 rounded-inner text-sm bg-surface-1 hairline input-focus"
        />
        <div class="flex flex-wrap items-center gap-2 text-xs">
          <label class="px-3 py-1.5 rounded-inner bg-surface-2 hairline cursor-pointer hover:bg-surface-3">
            上传 CSV / XLSX
            <input type="file" accept=".csv,.tsv,.xlsx,.xls,.ods" class="hidden" @change="parseFile" />
          </label>
          <AppButton size="sm" @click="parseFromCrm">从 CRM 导入</AppButton>
          <span class="text-ink-muted">当前已解析：{{ dataset.rows.length }} 行</span>
        </div>
        <textarea
          v-model="form.raw_text"
          rows="3"
          placeholder="或直接粘贴收件人：张三 <zhang@example.com>, li@example.com"
          class="w-full p-2.5 rounded-inner text-xs bg-surface-1 hairline input-focus"
        />
        <AppButton size="sm" @click="parseFromText">解析粘贴文本</AppButton>
      </div>
      <template #footer>
        <AppButton variant="ghost" @click="wizardOpen = false">取消</AppButton>
        <AppButton variant="primary" @click="createCampaign">创建任务</AppButton>
      </template>
    </AppModal>
  </div>
</template>
