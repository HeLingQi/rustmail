<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import AppModal from '@/components/atoms/AppModal.vue'
import AppButton from '@/components/atoms/AppButton.vue'
import AppInput from '@/components/atoms/AppInput.vue'
import { api } from '@/api/client'
import { useMailStore } from '@/stores/mail'
import { useToastStore } from '@/stores/toast'
import { Paperclip, X } from 'lucide-vue-next'

const props = defineProps<{
  open: boolean
  initialTo?: string
  initialSubject?: string
  initialBody?: string
  inReplyTo?: string | null
}>()
const emit = defineEmits<{ close: []; sent: [] }>()

const mail = useMailStore()
const toast = useToastStore()

const accountId = ref('')
const toText = ref('')
const ccText = ref('')
const bccText = ref('')
const showCcBcc = ref(false)
const subject = ref('')
const textBody = ref('')
const enableTracking = ref(true)
const scheduleTime = ref('')
const sending = ref(false)
const attachments = ref<{ filename: string; content_type: string; data_b64: string; size: number }[]>([])

const dirty = computed(() => !!(toText.value || subject.value || textBody.value || attachments.value.length))

watch(
  () => props.open,
  (val) => {
    if (!val) return
    accountId.value = mail.accounts[0]?.id || ''
    toText.value = props.initialTo || ''
    ccText.value = ''
    bccText.value = ''
    subject.value = props.initialSubject || ''
    textBody.value = props.initialBody || ''
    scheduleTime.value = ''
    attachments.value = []
    showCcBcc.value = false
  },
)

function splitAddrs(raw: string): string[] {
  return raw
    .split(/[,;，；\n]/)
    .map((s) => s.trim())
    .filter(Boolean)
}

function insertTemplate(id: string) {
  const tpl = mail.templates.find((t) => t.id === id)
  if (!tpl) return
  if (!subject.value) subject.value = tpl.subject
  textBody.value = textBody.value ? `${textBody.value}\n\n${tpl.html_body}` : tpl.html_body
}

function insertSignature(id: string) {
  const sig = mail.signatures.find((s) => s.id === id)
  if (!sig) return
  const plain = sig.html_body.replace(/<br\s*\/?>/gi, '\n').replace(/<[^>]+>/g, '').trim()
  textBody.value = `${textBody.value}\n\n${plain}`
}

async function onPickFiles(e: Event) {
  const input = e.target as HTMLInputElement
  const files = input.files
  if (!files) return
  for (const file of Array.from(files)) {
    const buf = await file.arrayBuffer()
    const bytes = new Uint8Array(buf)
    let binary = ''
    for (let i = 0; i < bytes.length; i++) binary += String.fromCharCode(bytes[i])
    attachments.value.push({
      filename: file.name,
      content_type: file.type || 'application/octet-stream',
      data_b64: btoa(binary),
      size: file.size,
    })
  }
  input.value = ''
}

function buildPayload() {
  return {
    account_id: accountId.value,
    to: splitAddrs(toText.value),
    cc: splitAddrs(ccText.value),
    bcc: splitAddrs(bccText.value),
    subject: subject.value,
    text_body: textBody.value,
    in_reply_to: props.inReplyTo || null,
    enable_tracking: enableTracking.value,
    attachments: attachments.value.map(({ filename, content_type, data_b64 }) => ({
      filename,
      content_type,
      data_b64,
    })),
  }
}

async function saveDraft() {
  if (!accountId.value) return toast.error('请先添加发件邮箱账号')
  try {
    await api.post('/api/messages/draft', buildPayload())
    toast.success('草稿已保存')
    await mail.refreshSideCounts()
    emit('close')
  } catch (e) {
    toast.error((e as Error).message)
  }
}

async function send() {
  if (!accountId.value) return toast.error('请先添加发件邮箱账号')
  const toList = splitAddrs(toText.value)
  if (toList.length === 0) return toast.error('请至少填写一个收件人邮箱')

  sending.value = true
  try {
    if (scheduleTime.value) {
      const ts = Math.floor(new Date(scheduleTime.value).getTime() / 1000)
      await api.post('/api/scheduled-sends', { ...buildPayload(), send_at: ts })
      toast.success('已加入定时发送队列')
    } else {
      await api.post('/api/messages/send', buildPayload())
      toast.success('邮件已发送')
    }
    await mail.refreshSideCounts()
    emit('sent')
    emit('close')
  } catch (e) {
    toast.error((e as Error).message)
  } finally {
    sending.value = false
  }
}
</script>

<template>
  <AppModal :open="open" title="写邮件" width="lg" :dirty="dirty" @close="emit('close')">
    <div class="space-y-3">
      <div class="flex flex-wrap items-center gap-2">
        <select
          v-model="accountId"
          class="h-9 px-3 rounded-inner text-sm bg-surface-1 text-ink-primary hairline input-focus"
        >
          <option v-for="acc in mail.accounts" :key="acc.id" :value="acc.id">
            {{ acc.name }} ({{ acc.email }})
          </option>
        </select>
        <button class="text-xs text-accent hover:underline" @click="showCcBcc = !showCcBcc">
          {{ showCcBcc ? '隐藏抄送/密送' : '抄送 / 密送' }}
        </button>
        <select
          class="h-8 px-2 rounded-inner text-xs bg-surface-2 text-ink-secondary hairline ml-auto"
          @change="insertTemplate(($event.target as HTMLSelectElement).value); ($event.target as HTMLSelectElement).value = ''"
        >
          <option value="">插入模板…</option>
          <option v-for="t in mail.templates" :key="t.id" :value="t.id">{{ t.name }}</option>
        </select>
        <select
          class="h-8 px-2 rounded-inner text-xs bg-surface-2 text-ink-secondary hairline"
          @change="insertSignature(($event.target as HTMLSelectElement).value); ($event.target as HTMLSelectElement).value = ''"
        >
          <option value="">插入签名…</option>
          <option v-for="s in mail.signatures" :key="s.id" :value="s.id">{{ s.name }}</option>
        </select>
      </div>

      <AppInput v-model="toText" placeholder="收件人（多个用逗号分隔）" />
      <template v-if="showCcBcc">
        <AppInput v-model="ccText" placeholder="抄送 Cc（可选）" />
        <AppInput v-model="bccText" placeholder="密送 Bcc（仅 SMTP 信封投递）" />
      </template>
      <AppInput v-model="subject" placeholder="邮件主题" />
      <textarea
        v-model="textBody"
        rows="9"
        placeholder="输入正文内容…"
        class="w-full p-3 rounded-inner text-sm bg-surface-1 text-ink-primary placeholder:text-ink-muted hairline input-focus resize-y"
      />

      <div class="flex flex-wrap items-center gap-3 text-xs text-ink-secondary">
        <label class="inline-flex items-center gap-1.5 cursor-pointer">
          <input v-model="enableTracking" type="checkbox" class="rounded" />
          <span>开启打开/点击追踪</span>
        </label>
        <label class="inline-flex items-center gap-1.5 cursor-pointer hover:text-ink-primary">
          <Paperclip :size="14" />
          <span>添加附件</span>
          <input type="file" multiple class="hidden" @change="onPickFiles" />
        </label>
        <label class="inline-flex items-center gap-1.5 ml-auto">
          <span>定时发送：</span>
          <input
            v-model="scheduleTime"
            type="datetime-local"
            class="h-7 px-2 rounded-inner bg-surface-2 hairline text-ink-primary text-xs"
          />
        </label>
      </div>

      <div v-if="attachments.length" class="flex flex-wrap gap-2">
        <span
          v-for="(att, idx) in attachments"
          :key="idx"
          class="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-inner bg-surface-3 text-xs"
        >
          {{ att.filename }}
          <button class="text-ink-muted hover:text-red-500" @click="attachments.splice(idx, 1)">
            <X :size="12" />
          </button>
        </span>
      </div>
    </div>

    <template #footer>
      <AppButton variant="ghost" @click="saveDraft">存草稿</AppButton>
      <AppButton variant="primary" :loading="sending" @click="send">
        {{ scheduleTime ? '定时发送' : '立即发送' }}
      </AppButton>
    </template>
  </AppModal>
</template>
