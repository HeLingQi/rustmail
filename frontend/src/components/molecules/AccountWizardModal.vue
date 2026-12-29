<script setup lang="ts">
import { computed, nextTick, onUnmounted, ref, watch } from 'vue'
import {
  CheckCircle2,
  Copy,
  ExternalLink,
  Eye,
  EyeOff,
  Loader2,
  SlidersHorizontal,
  Sparkles,
} from 'lucide-vue-next'
import AppModal from '@/components/atoms/AppModal.vue'
import AppBadge from '@/components/atoms/AppBadge.vue'
import AppButton from '@/components/atoms/AppButton.vue'
import AppInput from '@/components/atoms/AppInput.vue'
import { ApiError, api } from '@/api/client'
import { useMailStore } from '@/stores/mail'
import { useToastStore } from '@/stores/toast'
import { useImeEnter } from '@/composables/useImeEnter'
import type { AccountConfig, DiscoverAccountResponse, ProviderPreset } from '@/types'

const props = defineProps<{
  open: boolean
  editingAccountId?: string | null
}>()
const emit = defineEmits<{ close: []; saved: [] }>()

const mail = useMailStore()
const toast = useToastStore()
const { onCompositionEnd, isSafeEnter } = useImeEnter()

type DetectedSource = 'domain' | 'mx' | 'preset' | 'heuristic' | 'manual'

const step = ref<1 | 2 | 3>(1)
const email = ref('')
const accountName = ref('')
const userEditedName = ref(false)
const secretInput = ref('')
const showSecret = ref(false)
const oauthClientId = ref('')
const oauthClientSecret = ref('')
const oauthResultId = ref('')
const hasSavedSecret = ref(false)
const hasSavedOAuth = ref(false)

const selectedPresetId = ref<string | null>(null)
const detectedPreset = ref<ProviderPreset | null>(null)
const detectedSource = ref<DetectedSource>('manual')
const detectedMxHost = ref<string | null>(null)
const discovering = ref(false)
const showInlineServers = ref(false)
const useCustomOAuth = ref(false)

const testing = ref(false)
const saving = ref(false)
const saveAnywayVisible = ref(false)
const testMsg = ref<{ ok: boolean; text: string; hint?: string } | null>(null)
const emailInputWrap = ref<HTMLElement | null>(null)
let oauthPollTimer: ReturnType<typeof setInterval> | null = null
let oauthPollInFlight = false

function stopOAuthPolling() {
  if (oauthPollTimer) {
    clearInterval(oauthPollTimer)
    oauthPollTimer = null
  }
  oauthPollInFlight = false
}

function applyOAuthResult(
  ev: {
    ok: boolean
    result_id: string | null
    message: string
    authorized_email?: string | null
  },
  notify: boolean,
) {
  if (ev.ok && ev.result_id && oauthResultId.value === ev.result_id) {
    stopOAuthPolling()
    return
  }
  stopOAuthPolling()
  if (ev.ok && ev.result_id) {
    oauthResultId.value = ev.result_id
    let displayMsg = ev.message
    const authEmail = ev.authorized_email?.trim()
    const currentUser = (config.value.username || email.value).trim()
    if (authEmail && currentUser && authEmail.toLowerCase() !== currentUser.toLowerCase()) {
      config.value.username = authEmail
      displayMsg = `OAuth2 授权成功（微软实际授权账号：${authEmail}，与 ${currentUser} 不同，已自动将其设为 IMAP/SMTP 登录用户名），请点击「测试连接并保存」`
    }
    testMsg.value = { ok: true, text: displayMsg }
    if (notify) toast.success(displayMsg)
  } else {
    testMsg.value = { ok: false, text: ev.message || 'OAuth2 授权失败' }
    if (notify) toast.error(ev.message || 'OAuth2 授权失败')
  }
}

function startOAuthPolling(flowId: string) {
  stopOAuthPolling()
  const startedAt = Date.now()
  let pollErrors = 0
  oauthPollTimer = setInterval(async () => {
    if (!props.open || Date.now() - startedAt > 600_000) {
      stopOAuthPolling()
      return
    }
    if (oauthPollInFlight) return
    oauthPollInFlight = true
    try {
      const st = await api.get<{
        status: 'pending' | 'succeeded' | 'failed'
        ok?: boolean
        result_id?: string | null
        message?: string
        authorized_email?: string | null
      }>(`/api/oauth/status/${encodeURIComponent(flowId)}`)
      pollErrors = 0
      if (st.status === 'succeeded' || st.status === 'failed') {
        applyOAuthResult(
          {
            ok: Boolean(st.ok),
            result_id: st.result_id ?? null,
            message: st.message || '',
            authorized_email: st.authorized_email ?? null,
          },
          true,
        )
      }
    } catch (err) {
      if (err instanceof ApiError && (err.status === 401 || err.status === 403 || err.status === 404)) {
        stopOAuthPolling()
        return
      }
      pollErrors += 1
      if (pollErrors >= 5) {
        stopOAuthPolling()
      }
    } finally {
      oauthPollInFlight = false
    }
  }, 1500)
}

onUnmounted(stopOAuthPolling)

const config = ref<AccountConfig>(defaultConfig())

function defaultConfig(): AccountConfig {
  return {
    protocol: 'imap',
    imap_host: '',
    imap_port: 993,
    imap_tls: 'implicit_tls',
    pop3_host: '',
    pop3_port: 995,
    pop3_tls: 'implicit_tls',
    smtp_host: '',
    smtp_port: 465,
    smtp_tls: 'implicit_tls',
    username: '',
    auth_mode: 'password',
    keep_on_server: true,
    oauth_provider: null,
    oauth_client_id: null,
  }
}

const currentPreset = computed<ProviderPreset | null>(() => {
  if (detectedPreset.value) return detectedPreset.value
  if (!selectedPresetId.value) return null
  return mail.presets.find((p) => p.id === selectedPresetId.value) || null
})

const PERSONAL_MICROSOFT_DOMAINS = ['outlook.com', 'hotmail.com', 'live.com', 'msn.com']

const isPersonalMicrosoftEmail = computed(() => {
  const v = email.value.trim().toLowerCase()
  const at = v.lastIndexOf('@')
  return at > 0 && PERSONAL_MICROSOFT_DOMAINS.includes(v.slice(at + 1))
})

const isOAuthCapable = computed(() => {
  return (
    config.value.auth_mode === 'oauth2' ||
    currentPreset.value?.auth_mode === 'oauth2' ||
    selectedPresetId.value === 'gmail' ||
    selectedPresetId.value === 'outlook'
  )
})

const activeOAuthProvider = computed<'outlook' | 'gmail' | null>(() => {
  const p = (selectedPresetId.value || config.value.oauth_provider || '').toLowerCase()
  return p === 'outlook' || p === 'gmail' ? p : null
})

const hasSharedOAuth = computed(() =>
  activeOAuthProvider.value ? Boolean(mail.sharedOAuth[activeOAuthProvider.value]) : false,
)

const activeGuide = computed(() => {
  const preset = currentPreset.value
  if (!preset) return null
  const byMode = preset.auth_guides?.[config.value.auth_mode]
  if (byMode && byMode.steps.length) return byMode
  return {
    steps: preset.guide_steps,
    help_url: preset.help_url,
    help_label: `前往 ${preset.label} 获取授权码 / 设置`,
  }
})

const emailValid = computed(() => {
  const v = email.value.trim()
  const at = v.lastIndexOf('@')
  return at > 0 && at < v.length - 3 && v.slice(at + 1).includes('.')
})

const sourceBadge = computed(() => {
  switch (detectedSource.value) {
    case 'domain':
      return { label: '域名识别', tone: 'green' as const }
    case 'mx':
      return { label: 'MX 自动识别', tone: 'green' as const }
    case 'preset':
      return { label: '预设模板', tone: 'blue' as const }
    case 'heuristic':
      return { label: '推荐参数', tone: 'amber' as const }
    default:
      return { label: '手动配置', tone: 'neutral' as const }
  }
})

const serverSummary = computed(() => {
  const inProto = config.value.protocol === 'imap' ? 'IMAP' : 'POP3'
  const inHost = config.value.protocol === 'imap' ? config.value.imap_host : config.value.pop3_host
  const inPort = config.value.protocol === 'imap' ? config.value.imap_port : config.value.pop3_port
  const inTls =
    (config.value.protocol === 'imap' ? config.value.imap_tls : config.value.pop3_tls) ===
    'implicit_tls'
      ? 'SSL'
      : 'STARTTLS'
  const smtpTls = config.value.smtp_tls === 'implicit_tls' ? 'SSL' : 'STARTTLS'
  return `${inProto} ${inHost || '未设置'}:${inPort} ${inTls} · SMTP ${config.value.smtp_host || '未设置'}:${config.value.smtp_port} ${smtpTls}`
})

const secretLabel = computed(() => {
  if (currentPreset.value?.id === 'icloud') return 'App 专用密码'
  if (isOAuthCapable.value) return '应用专用密码'
  if (currentPreset.value && currentPreset.value.id !== 'custom') {
    return '授权码 / 客户端专用密码'
  }
  return '邮箱密码 / 授权码'
})

function matchLocalPresetByEmail(rawEmail: string): ProviderPreset | null {
  const v = rawEmail.trim().toLowerCase()
  const at = v.lastIndexOf('@')
  if (at <= 0) return null
  const domain = v.slice(at + 1)
  return mail.presets.find((p) => p.domains.includes(domain)) || null
}

function applyPresetToConfig(p: ProviderPreset, addr?: string) {
  selectedPresetId.value = p.id
  detectedPreset.value = p
  config.value = {
    protocol: config.value.protocol || 'imap',
    imap_host: p.imap_host,
    imap_port: p.imap_port,
    imap_tls: p.imap_tls,
    pop3_host: p.pop3_host,
    pop3_port: p.pop3_port,
    pop3_tls: p.pop3_tls,
    smtp_host: p.smtp_host,
    smtp_port: p.smtp_port,
    smtp_tls: p.smtp_tls,
    username: addr?.trim() || email.value.trim(),
    auth_mode: p.auth_mode,
    keep_on_server: true,
    oauth_provider: p.auth_mode === 'oauth2' ? p.id : null,
    oauth_client_id: oauthClientId.value.trim() || null,
  }
  if (!userEditedName.value) {
    accountName.value = p.label
  }
}

watch(isPersonalMicrosoftEmail, (isMs) => {
  if (isMs && config.value.auth_mode === 'password') {
    config.value.auth_mode = 'oauth2'
    config.value.oauth_provider = 'outlook'
    selectedPresetId.value = 'outlook'
  }
})

watch(email, (val) => {
  if (props.editingAccountId) return
  const matched = matchLocalPresetByEmail(val)
  if (matched) {
    applyPresetToConfig(matched, val)
    detectedSource.value = 'domain'
    detectedMxHost.value = null
    showInlineServers.value = false
  } else if (detectedSource.value === 'domain') {
    detectedSource.value = 'manual'
    detectedPreset.value = null
    selectedPresetId.value = null
  }
})

watch(
  () => props.open,
  async (val) => {
    if (!val) {
      stopOAuthPolling()
      return
    }
    stopOAuthPolling()
    testMsg.value = null
    saveAnywayVisible.value = false
    secretInput.value = ''
    showSecret.value = false
    oauthClientSecret.value = ''
    oauthResultId.value = ''
    hasSavedSecret.value = false
    hasSavedOAuth.value = false
    userEditedName.value = false
    detectedMxHost.value = null
    showInlineServers.value = false

    if (props.editingAccountId) {
      step.value = 2
      const res = await api.get<{
        account: { name: string; email: string }
        config: AccountConfig
        has_password: boolean
        has_oauth_tokens: boolean
      }>(`/api/accounts/${props.editingAccountId}`)
      accountName.value = res.account.name
      userEditedName.value = true
      email.value = res.account.email
      config.value = res.config
      oauthClientId.value = res.config.oauth_client_id || ''
      hasSavedSecret.value = res.has_password
      hasSavedOAuth.value = res.has_oauth_tokens
      const matched = matchLocalPresetByEmail(res.account.email)
      detectedPreset.value = matched
      selectedPresetId.value = matched?.id || res.config.oauth_provider || null
      detectedSource.value = matched ? 'domain' : 'manual'
      useCustomOAuth.value = Boolean(res.config.oauth_client_id?.trim())
      if (isPersonalMicrosoftEmail.value && config.value.auth_mode === 'password') {
        config.value.auth_mode = 'oauth2'
        config.value.oauth_provider = 'outlook'
      }
    } else {
      step.value = 1
      accountName.value = ''
      email.value = ''
      oauthClientId.value = ''
      useCustomOAuth.value = false
      selectedPresetId.value = null
      detectedPreset.value = null
      detectedSource.value = 'manual'
      config.value = defaultConfig()
      await nextTick()
      emailInputWrap.value?.querySelector('input')?.focus()
    }
  },
)

watch(
  () => mail.lastOAuthResult,
  (ev) => {
    if (!props.open || !ev) return
    applyOAuthResult(ev, false)
  },
)

function buildFailureHint(errText: string): string {
  const lower = errText.toLowerCase()
  if (lower.includes('basic authentication is disabled')) {
    return '提示：微软已彻底停用个人邮箱（Live / Outlook / Hotmail）的密码与应用密码登录，请切换为「OAuth2 安全授权」。'
  }
  if (lower.includes('authenticated but not connected')) {
    return '提示：微软已认可 OAuth2 令牌但拒绝绑定 IMAP 会话。请确认授权账号与微软「主要别名」一致（可在第 3 步核对登录用户名）、网页端已保存开启 IMAP，并在 account.live.com/activity 检查是否拦截了服务器 IP。'
  }
  if (lower.includes('auth') || lower.includes('login') || lower.includes('535') || lower.includes('认证') || lower.includes('密码')) {
    if (currentPreset.value && currentPreset.value.auth_mode === 'password') {
      return `提示：${currentPreset.value.label} 通常需要填写「授权码 / 客户端专用密码」，而非网页登录密码。`
    }
    return '提示：请确认登录用户名和授权码/密码是否正确，且已在网页端开启 IMAP/SMTP 服务。'
  }
  if (lower.includes('timeout') || lower.includes('refused') || lower.includes('dns') || lower.includes('超时') || lower.includes('连接')) {
    return '提示：无法连接到邮件服务器，请点击「修改服务器参数」核对服务器域名、端口与加密方式。'
  }
  return '提示：可核对授权码或点击「修改服务器参数」检查域名和端口。'
}

async function continueFromEmail() {
  const addr = email.value.trim()
  if (!emailValid.value) {
    toast.error('请输入完整的邮箱地址')
    return
  }
  testMsg.value = null
  saveAnywayVisible.value = false

  // Known domain: instant offline auto-fill.
  const localMatch = matchLocalPresetByEmail(addr)
  if (localMatch) {
    applyPresetToConfig(localMatch, addr)
    detectedSource.value = 'domain'
    detectedMxHost.value = null
    showInlineServers.value = false
    step.value = 2
    return
  }

  // User already clicked a preset chip manually.
  if (detectedSource.value === 'preset' && currentPreset.value) {
    config.value.username = addr
    step.value = 2
    return
  }

  // Unknown domain: ask backend to auto-discover via MX / heuristics.
  discovering.value = true
  try {
    const res = await api.post<DiscoverAccountResponse>('/api/accounts/discover', { email: addr })
    config.value = res.config
    detectedSource.value = res.detected_by
    detectedMxHost.value = res.mx_host
    detectedPreset.value = res.preset
    selectedPresetId.value = res.preset?.id || null
    if (!userEditedName.value && res.suggested_name) {
      accountName.value = res.suggested_name
    }
    showInlineServers.value = res.detected_by === 'heuristic'
    step.value = 2
  } catch (e) {
    toast.error((e as Error).message)
  } finally {
    discovering.value = false
  }
}

async function pickPresetChip(preset: ProviderPreset | 'custom') {
  testMsg.value = null
  saveAnywayVisible.value = false
  if (preset === 'custom') {
    selectedPresetId.value = null
    detectedPreset.value = null
    detectedSource.value = 'manual'
    detectedMxHost.value = null
    config.value = defaultConfig()
    showInlineServers.value = true
    step.value = 2
    return
  }
  applyPresetToConfig(preset)
  detectedSource.value = 'preset'
  detectedMxHost.value = null
  showInlineServers.value = false
  if (emailValid.value) {
    config.value.username = email.value.trim()
    step.value = 2
  } else {
    toast.info(`已预填 ${preset.label} 参数，请输入完整邮箱地址`)
    await nextTick()
    emailInputWrap.value?.querySelector('input')?.focus()
  }
}

function onEmailEnter(e: KeyboardEvent) {
  if (isSafeEnter(e)) {
    e.preventDefault()
    continueFromEmail()
  }
}

function onIncomingTlsChange(nextTls: 'implicit_tls' | 'start_tls') {
  if (config.value.protocol === 'imap') {
    config.value.imap_tls = nextTls
    config.value.imap_port = nextTls === 'implicit_tls' ? 993 : 143
  } else {
    config.value.pop3_tls = nextTls
    config.value.pop3_port = nextTls === 'implicit_tls' ? 995 : 110
  }
}

function onSmtpTlsChange(nextTls: 'implicit_tls' | 'start_tls') {
  config.value.smtp_tls = nextTls
  config.value.smtp_port = nextTls === 'implicit_tls' ? 465 : 587
}

async function copyRedirectUri() {
  try {
    await navigator.clipboard.writeText(mail.oauthRedirectUri)
    toast.success('回调地址已复制')
  } catch {
    toast.error('复制失败，请手动选中复制')
  }
}

async function startSharedOAuth() {
  try {
    const provider = activeOAuthProvider.value || selectedPresetId.value
    config.value.oauth_provider = provider
    config.value.oauth_client_id = null
    oauthClientId.value = ''
    oauthClientSecret.value = ''
    oauthResultId.value = ''
    mail.lastOAuthResult = null
    const res = await api.post<{ authorize_url: string; flow_id?: string }>('/api/oauth/start', {
      provider,
      login_hint: email.value.trim() || undefined,
    })
    window.open(res.authorize_url, '_blank', 'noopener,noreferrer,width=560,height=680')
    if (res.flow_id) startOAuthPolling(res.flow_id)
    toast.info('已在新窗口打开 OAuth2 授权页面，完成授权后将自动回传')
  } catch (e) {
    toast.error((e as Error).message)
  }
}

async function startOAuth() {
  try {
    config.value.oauth_provider = selectedPresetId.value
    config.value.oauth_client_id = oauthClientId.value.trim()
    oauthResultId.value = ''
    mail.lastOAuthResult = null
    const res = await api.post<{ authorize_url: string; flow_id?: string }>('/api/oauth/start', {
      provider: selectedPresetId.value,
      login_hint: email.value.trim() || undefined,
      client_id: oauthClientId.value.trim(),
      client_secret: oauthClientSecret.value.trim() || undefined,
    })
    window.open(res.authorize_url, '_blank', 'noopener,noreferrer,width=560,height=680')
    if (res.flow_id) startOAuthPolling(res.flow_id)
    toast.info('已在新窗口打开 OAuth2 授权页面，完成授权后将自动回传')
  } catch (e) {
    toast.error((e as Error).message)
  }
}

function preparePayload() {
  const addr = email.value.trim()
  config.value.username = config.value.username.trim() || addr
  config.value.oauth_client_id = oauthClientId.value.trim() || null
  return {
    name: accountName.value.trim() || currentPreset.value?.label || addr,
    email: addr,
    config: config.value,
    password: secretInput.value || undefined,
    oauth_client_secret: oauthClientSecret.value.trim() || undefined,
    oauth_result_id: oauthResultId.value || undefined,
    enabled: true,
  }
}

async function runTest(): Promise<boolean> {
  if (!emailValid.value) {
    testMsg.value = { ok: false, text: '请先填写完整邮箱地址' }
    return false
  }
  if (config.value.auth_mode === 'oauth2' && !oauthResultId.value && !hasSavedOAuth.value) {
    testMsg.value = { ok: false, text: '请先点击上方「发起 OAuth2 授权」完成邮箱登录授权' }
    return false
  }
  testing.value = true
  testMsg.value = null
  if (config.value.auth_mode === 'oauth2' && hasSharedOAuth.value && !useCustomOAuth.value) {
    oauthClientId.value = ''
    oauthClientSecret.value = ''
  }
  try {
    config.value.username = config.value.username.trim() || email.value.trim()
    config.value.oauth_client_id = oauthClientId.value.trim() || null
    const res = await api.post<{ ok: boolean; message: string }>('/api/accounts/test', {
      account_id: props.editingAccountId || undefined,
      config: config.value,
      password: secretInput.value || undefined,
      oauth_client_secret: oauthClientSecret.value.trim() || undefined,
      oauth_result_id: oauthResultId.value || undefined,
    })
    if (res.ok) {
      testMsg.value = { ok: true, text: res.message }
      saveAnywayVisible.value = false
      return true
    }
    testMsg.value = { ok: false, text: res.message, hint: buildFailureHint(res.message) }
    saveAnywayVisible.value = true
    return false
  } catch (e) {
    const msg = (e as Error).message
    testMsg.value = { ok: false, text: msg, hint: buildFailureHint(msg) }
    saveAnywayVisible.value = true
    return false
  } finally {
    testing.value = false
  }
}

async function persistAccount() {
  saving.value = true
  try {
    const payload = preparePayload()
    if (config.value.auth_mode === 'oauth2' && hasSharedOAuth.value && !useCustomOAuth.value) {
      payload.config.oauth_client_id = null
      payload.oauth_client_secret = undefined
    }
    if (props.editingAccountId) {
      await api.put(`/api/accounts/${props.editingAccountId}`, payload)
      toast.success('账号配置已更新')
    } else {
      await api.post('/api/accounts', payload)
      toast.success('邮箱账号已添加，正在后台首次收信')
    }
    await mail.loadAccounts()
    emit('saved')
    emit('close')
  } catch (e) {
    toast.error((e as Error).message)
  } finally {
    saving.value = false
  }
}

async function testAndSave() {
  if (!emailValid.value) {
    toast.error('请输入有效的邮箱地址')
    return
  }
  const hasNewCred = Boolean(secretInput.value || oauthResultId.value)
  const hasExistingCred = hasSavedSecret.value || hasSavedOAuth.value
  if (!hasNewCred && !hasExistingCred && config.value.auth_mode === 'password') {
    toast.error(`请先填写${secretLabel.value}`)
    return
  }
  const ok = await runTest()
  if (ok) {
    await persistAccount()
  }
}
</script>

<template>
  <AppModal
    :open="open"
    :title="editingAccountId ? '编辑邮箱账号' : '添加邮箱账号'"
    width="lg"
    :dirty="step > 1 && (!!email || !!secretInput)"
    @close="emit('close')"
  >
    <!-- Visual 3-step stepper -->
    <div v-if="!editingAccountId" class="flex items-center gap-2 mb-5 text-xs">
      <button
        v-for="s in ([
          [1, '1. 输入邮箱'],
          [2, '2. 授权与验证'],
          [3, '3. 服务器参数'],
        ] as const)"
        :key="s[0]"
        type="button"
        class="flex-1 py-1.5 px-2 rounded-inner text-center transition-colors truncate"
        :class="
          step === s[0]
            ? 'bg-accent text-white font-medium'
            : step > s[0]
              ? 'bg-accent-soft text-accent'
              : 'bg-surface-2 text-ink-muted'
        "
        @click="s[0] === 1 ? (step = 1) : emailValid ? (step = s[0]) : undefined"
      >
        {{ s[1] }}
      </button>
    </div>

    <!-- Step 1: Email-first smart auto-detect -->
    <div v-if="step === 1" class="space-y-4">
      <div ref="emailInputWrap" class="space-y-1.5">
        <label class="block text-sm font-medium text-ink-primary">输入你的邮箱地址</label>
        <p class="text-xs text-ink-muted">
          系统将自动识别邮箱服务商（含企业域名 MX 解析）并带入 IMAP/SMTP 参数与授权引导。
        </p>
        <AppInput
          v-model="email"
          type="email"
          placeholder="例如：name@qq.com / work@company.com"
          class="h-11 text-sm"
          @compositionend="onCompositionEnd"
          @keydown="onEmailEnter"
        />
      </div>

      <div
        v-if="currentPreset && (detectedSource === 'domain' || detectedSource === 'preset')"
        class="flex items-start gap-2 p-3 rounded-inner bg-emerald-500/10 text-xs text-emerald-700 dark:text-emerald-400"
      >
        <CheckCircle2 :size="16" class="shrink-0 mt-0.5" />
        <div class="space-y-0.5 min-w-0">
          <div class="font-medium">
            {{ detectedSource === 'domain' ? `已自动识别为 ${currentPreset.label}` : `已选择 ${currentPreset.label} 模板` }}
          </div>
          <div class="opacity-90 break-all">
            自动带入 IMAP {{ currentPreset.imap_host }}:{{ currentPreset.imap_port }} · SMTP {{ currentPreset.smtp_host }}:{{ currentPreset.smtp_port }}
          </div>
        </div>
      </div>

      <div
        v-else-if="discovering"
        class="flex items-center gap-2 p-3 rounded-inner bg-surface-2 text-xs text-ink-secondary"
      >
        <Loader2 :size="15" class="animate-spin text-accent" />
        <span>正在通过 DNS MX 自动识别邮箱服务商…</span>
      </div>

      <div class="space-y-2 pt-1">
        <div class="text-xs text-ink-muted">常见邮箱快捷预设：</div>
        <div class="grid grid-cols-2 sm:grid-cols-3 gap-2">
          <button
            v-for="p in mail.presets"
            :key="p.id"
            type="button"
            class="px-3 py-2 rounded-inner hairline text-left transition-colors"
            :class="
              selectedPresetId === p.id
                ? 'bg-accent-soft border-accent text-accent'
                : 'bg-surface-2 hover:bg-surface-3 text-ink-primary'
            "
            @click="pickPresetChip(p)"
          >
            <div class="text-xs font-medium truncate">{{ p.label }}</div>
            <div class="text-[11px] text-ink-muted truncate mt-0.5">
              {{ p.domains[0] ? `@${p.domains[0]}` : p.imap_host }}
            </div>
          </button>
          <button
            type="button"
            class="px-3 py-2 rounded-inner hairline text-left bg-surface-2 hover:bg-surface-3 text-ink-primary transition-colors"
            @click="pickPresetChip('custom')"
          >
            <div class="text-xs font-medium">自定义服务器</div>
            <div class="text-[11px] text-ink-muted mt-0.5">手动填写参数</div>
          </button>
        </div>
      </div>
    </div>

    <!-- Step 2: Contextual guide & credential -->
    <div v-else-if="step === 2" class="space-y-4">
      <div class="p-3 rounded-inner bg-surface-2 hairline flex flex-wrap items-center justify-between gap-2">
        <div class="min-w-0 space-y-1">
          <div class="flex flex-wrap items-center gap-2">
            <span class="text-sm font-medium text-ink-primary truncate">{{ email || '未填写邮箱' }}</span>
            <AppBadge :tone="sourceBadge.tone">{{ sourceBadge.label }}</AppBadge>
            <span v-if="detectedMxHost && detectedSource === 'mx'" class="text-[11px] text-ink-muted truncate">
              MX: {{ detectedMxHost }}
            </span>
          </div>
          <div class="text-[11px] text-ink-muted break-all">{{ serverSummary }}</div>
        </div>
        <button
          type="button"
          class="inline-flex items-center gap-1 text-xs text-accent hover:underline shrink-0"
          @click="step = 3"
        >
          <SlidersHorizontal :size="13" />
          修改服务器参数
        </button>
      </div>

      <!-- Inline quick server confirmation for heuristic / manual domains -->
      <div
        v-if="showInlineServers"
        class="p-3 rounded-inner bg-amber-500/10 hairline space-y-2.5 text-xs"
      >
        <div class="flex items-center gap-1.5 font-medium text-amber-700 dark:text-amber-400">
          <Sparkles :size="14" />
          <span>未匹配到已知服务商，已按域名推荐以下参数（可按需修改）：</span>
        </div>
        <div class="grid grid-cols-1 sm:grid-cols-3 gap-2">
          <label class="space-y-1 sm:col-span-2">
            <span class="text-ink-secondary">IMAP 服务器</span>
            <AppInput v-model="config.imap_host" placeholder="imap.example.com" />
          </label>
          <label class="space-y-1">
            <span class="text-ink-secondary">端口</span>
            <AppInput
              :model-value="config.imap_port"
              type="number"
              @update:model-value="config.imap_port = Number($event)"
            />
          </label>
        </div>
        <div class="grid grid-cols-1 sm:grid-cols-3 gap-2">
          <label class="space-y-1 sm:col-span-2">
            <span class="text-ink-secondary">SMTP 服务器</span>
            <AppInput v-model="config.smtp_host" placeholder="smtp.example.com" />
          </label>
          <label class="space-y-1">
            <span class="text-ink-secondary">端口</span>
            <AppInput
              :model-value="config.smtp_port"
              type="number"
              @update:model-value="config.smtp_port = Number($event)"
            />
          </label>
        </div>
      </div>

      <!-- Only show auth mode switch for OAuth2-capable providers -->
      <div v-if="isOAuthCapable" class="flex flex-wrap gap-2 items-center text-xs">
        <span class="text-ink-secondary">登录方式：</span>
        <button
          type="button"
          class="px-2.5 py-1 rounded-inner"
          :class="config.auth_mode === 'oauth2' ? 'bg-accent text-white' : 'bg-surface-3 text-ink-secondary'"
          @click="config.auth_mode = 'oauth2'; if (!config.oauth_provider && selectedPresetId) config.oauth_provider = selectedPresetId"
        >
          OAuth2 安全授权
        </button>
        <button
          v-if="!isPersonalMicrosoftEmail"
          type="button"
          class="px-2.5 py-1 rounded-inner"
          :class="config.auth_mode === 'password' ? 'bg-accent text-white' : 'bg-surface-3 text-ink-secondary'"
          @click="config.auth_mode = 'password'"
        >
          应用专用密码
        </button>
        <span v-else class="text-[11px] text-ink-muted">
          微软已对个人邮箱停用密码与应用密码，仅支持 OAuth2 授权
        </span>
      </div>

      <!-- Step-by-step guide synced with selected login mode -->
      <div
        v-if="currentPreset && activeGuide && !(config.auth_mode === 'oauth2' && hasSharedOAuth && !useCustomOAuth)"
        class="p-3.5 rounded-inner bg-accent-soft/80 text-xs text-ink-primary space-y-2"
      >
        <div class="flex flex-wrap items-center justify-between gap-2">
          <span class="font-semibold">{{ currentPreset.label }} 配置引导：</span>
          <a
            v-if="activeGuide.help_url"
            :href="activeGuide.help_url"
            target="_blank"
            rel="noopener noreferrer"
            class="inline-flex items-center gap-1 text-accent font-medium hover:underline"
          >
            {{ activeGuide.help_label }}
            <ExternalLink :size="12" />
          </a>
        </div>
        <ol class="list-decimal list-inside text-ink-secondary space-y-1 leading-relaxed">
          <li v-for="(s, idx) in activeGuide.steps" :key="idx">{{ s }}</li>
        </ol>
      </div>

      <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
        <label class="block text-xs text-ink-secondary space-y-1">
          <span>邮箱地址</span>
          <AppInput v-model="email" type="email" placeholder="name@example.com" />
        </label>
        <label class="block text-xs text-ink-secondary space-y-1">
          <span>账号显示名称</span>
          <AppInput
            v-model="accountName"
            placeholder="例如：工作邮箱"
            @input="userEditedName = true"
          />
        </label>
      </div>

      <!-- Password / Auth-code input -->
      <div v-if="config.auth_mode === 'password'" class="space-y-1">
        <label class="block text-xs text-ink-secondary space-y-1">
          <span>{{ secretLabel }}</span>
          <div class="relative">
            <AppInput
              v-model="secretInput"
              :type="showSecret ? 'text' : 'password'"
              :placeholder="hasSavedSecret ? '留空保留已保存的加密凭据' : `请粘贴${secretLabel}`"
              class="pr-10"
            />
            <button
              type="button"
              class="absolute right-2.5 top-1/2 -translate-y-1/2 text-ink-muted hover:text-ink-primary"
              :aria-label="showSecret ? '隐藏凭据' : '显示凭据'"
              @click="showSecret = !showSecret"
            >
              <EyeOff v-if="showSecret" :size="15" />
              <Eye v-else :size="15" />
            </button>
          </div>
        </label>
      </div>

      <!-- OAuth2 section -->
      <div v-else class="space-y-3">
        <template v-if="hasSharedOAuth && !useCustomOAuth">
          <div class="flex flex-wrap items-center justify-between gap-2 text-xs bg-accent-soft/80 text-ink-primary p-3 rounded-inner">
            <span>
              已启用平台共用 {{ currentPreset?.label || 'OAuth2' }} 授权应用，无需填写 Client ID，直接点击下方按钮登录邮箱即可。
            </span>
            <button
              type="button"
              class="text-accent hover:underline shrink-0"
              @click="useCustomOAuth = true"
            >
              改用自定义 OAuth2 应用
            </button>
          </div>
        </template>
        <template v-else>
          <div v-if="hasSharedOAuth" class="flex justify-end">
            <button
              type="button"
              class="text-xs text-accent hover:underline"
              @click="useCustomOAuth = false; oauthClientId = ''; oauthClientSecret = ''"
            >
              返回使用平台共用凭据
            </button>
          </div>
          <div class="flex items-center justify-between gap-2 text-xs text-ink-muted bg-surface-2 p-2.5 rounded-inner hairline">
            <span class="break-all">回调地址：{{ mail.oauthRedirectUri }}</span>
            <button
              type="button"
              class="inline-flex items-center gap-1 text-accent hover:underline shrink-0"
              @click="copyRedirectUri"
            >
              <Copy :size="13" />
              复制
            </button>
          </div>
          <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
            <label class="block text-xs text-ink-secondary space-y-1">
              <span>OAuth2 Client ID</span>
              <AppInput v-model="oauthClientId" placeholder="Google / Microsoft Client ID" />
            </label>
            <label class="block text-xs text-ink-secondary space-y-1">
              <span>Client Secret（可选）</span>
              <AppInput v-model="oauthClientSecret" type="password" placeholder="Web 客户端密钥（如有）" />
            </label>
          </div>
        </template>
        <div class="flex items-center gap-3">
          <AppButton variant="primary" size="sm" @click="hasSharedOAuth && !useCustomOAuth ? startSharedOAuth() : startOAuth()">
            发起 OAuth2 授权
          </AppButton>
          <span v-if="oauthResultId" class="text-xs text-emerald-600">已完成授权，请点击保存</span>
          <span v-else-if="hasSavedOAuth" class="text-xs text-ink-muted">已存在有效授权凭据</span>
        </div>
      </div>

      <div
        v-if="testMsg"
        class="text-xs px-3 py-2.5 rounded-inner space-y-1"
        :class="
          testMsg.ok
            ? 'bg-emerald-500/10 text-emerald-700 dark:text-emerald-400'
            : 'bg-red-500/10 text-red-600 dark:text-red-400'
        "
      >
        <div>{{ testMsg.text }}</div>
        <div v-if="testMsg.hint" class="opacity-90">{{ testMsg.hint }}</div>
      </div>
    </div>

    <!-- Step 3: Full server parameters -->
    <div v-else class="space-y-4">
      <div class="flex gap-2 items-center text-xs">
        <span class="text-ink-secondary">收信协议：</span>
        <button
          type="button"
          class="px-2.5 py-1 rounded-inner"
          :class="config.protocol === 'imap' ? 'bg-accent text-white' : 'bg-surface-3 text-ink-secondary'"
          @click="config.protocol = 'imap'"
        >
          IMAP（推荐）
        </button>
        <button
          type="button"
          class="px-2.5 py-1 rounded-inner"
          :class="config.protocol === 'pop3' ? 'bg-accent text-white' : 'bg-surface-3 text-ink-secondary'"
          @click="config.protocol = 'pop3'"
        >
          POP3
        </button>
      </div>

      <div class="grid grid-cols-1 sm:grid-cols-4 gap-3">
        <label class="text-xs text-ink-secondary space-y-1 sm:col-span-2">
          <span>{{ config.protocol === 'imap' ? 'IMAP 服务器' : 'POP3 服务器' }}</span>
          <AppInput v-if="config.protocol === 'imap'" v-model="config.imap_host" />
          <AppInput v-else v-model="config.pop3_host" />
        </label>
        <label class="text-xs text-ink-secondary space-y-1">
          <span>端口</span>
          <AppInput
            v-if="config.protocol === 'imap'"
            :model-value="config.imap_port"
            type="number"
            @update:model-value="config.imap_port = Number($event)"
          />
          <AppInput
            v-else
            :model-value="config.pop3_port"
            type="number"
            @update:model-value="config.pop3_port = Number($event)"
          />
        </label>
        <label class="text-xs text-ink-secondary space-y-1">
          <span>加密方式</span>
          <select
            :value="config.protocol === 'imap' ? config.imap_tls : config.pop3_tls"
            class="w-full h-9 px-2 rounded-inner text-xs bg-surface-1 hairline"
            @change="onIncomingTlsChange(($event.target as HTMLSelectElement).value as 'implicit_tls' | 'start_tls')"
          >
            <option value="implicit_tls">SSL/TLS</option>
            <option value="start_tls">STARTTLS</option>
          </select>
        </label>
      </div>

      <div class="grid grid-cols-1 sm:grid-cols-4 gap-3">
        <label class="text-xs text-ink-secondary space-y-1 sm:col-span-2">
          <span>SMTP 发信服务器</span>
          <AppInput v-model="config.smtp_host" />
        </label>
        <label class="text-xs text-ink-secondary space-y-1">
          <span>端口</span>
          <AppInput
            :model-value="config.smtp_port"
            type="number"
            @update:model-value="config.smtp_port = Number($event)"
          />
        </label>
        <label class="text-xs text-ink-secondary space-y-1">
          <span>加密方式</span>
          <select
            :value="config.smtp_tls"
            class="w-full h-9 px-2 rounded-inner text-xs bg-surface-1 hairline"
            @change="onSmtpTlsChange(($event.target as HTMLSelectElement).value as 'implicit_tls' | 'start_tls')"
          >
            <option value="implicit_tls">SSL/TLS</option>
            <option value="start_tls">STARTTLS</option>
          </select>
        </label>
      </div>

      <label class="text-xs text-ink-secondary space-y-1 block">
        <span>登录用户名（默认同邮箱地址）</span>
        <AppInput v-model="config.username" :placeholder="email" />
      </label>

      <div
        v-if="testMsg"
        class="text-xs px-3 py-2.5 rounded-inner space-y-1"
        :class="
          testMsg.ok
            ? 'bg-emerald-500/10 text-emerald-700 dark:text-emerald-400'
            : 'bg-red-500/10 text-red-600 dark:text-red-400'
        "
      >
        <div>{{ testMsg.text }}</div>
        <div v-if="testMsg.hint" class="opacity-90">{{ testMsg.hint }}</div>
      </div>
    </div>

    <template #footer>
      <template v-if="step === 1">
        <AppButton variant="ghost" @click="emit('close')">取消</AppButton>
        <AppButton
          variant="primary"
          :loading="discovering"
          :disabled="!emailValid"
          @click="continueFromEmail"
        >
          下一步
        </AppButton>
      </template>
      <template v-else>
        <AppButton v-if="!editingAccountId || step === 3" variant="ghost" @click="step = (step - 1) as 1 | 2">
          上一步
        </AppButton>
        <AppButton v-if="saveAnywayVisible" variant="ghost" :loading="saving" @click="persistAccount">
          仍要直接保存
        </AppButton>
        <AppButton :loading="testing" @click="runTest">仅测试连接</AppButton>
        <AppButton variant="primary" :loading="testing || saving" @click="testAndSave">
          测试连接并保存
        </AppButton>
      </template>
    </template>
  </AppModal>
</template>
