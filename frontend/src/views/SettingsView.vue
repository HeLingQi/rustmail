<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useRouter } from 'vue-router'
import {
  Activity,
  ChevronLeft,
  ChevronRight,
  Copy,
  Database,
  Download,
  FileText,
  KeyRound,
  LayoutGrid,
  LogOut,
  Mail,
  Palette,
  PenLine,
  Plus,
  RefreshCw,
  SlidersHorizontal,
  Sparkles,
  Tag as TagIcon,
  Users,
} from 'lucide-vue-next'
import { api } from '@/api/client'
import { useAuthStore } from '@/stores/auth'
import { useMailStore } from '@/stores/mail'
import { MAX_NAV_TABS, MIN_NAV_TABS, type NavTabKey, useNavStore } from '@/stores/nav'
import { useThemeStore } from '@/stores/theme'
import { useToastStore } from '@/stores/toast'
import { useHorizontalSwipe } from '@/composables/useHorizontalSwipe'
import { useMobileBackHistory } from '@/composables/useMobileBackHistory'
import {
  APP_BUILD_ID,
  APP_VERSION,
  checkForAppUpdate,
  checkingUpdate,
  forceUpdateApp,
  hasUpdate,
  latestBuildId,
  latestVersion,
  updatingApp,
} from '@/utils/appUpdate'
import AppButton from '@/components/atoms/AppButton.vue'
import AppInput from '@/components/atoms/AppInput.vue'
import AppBadge from '@/components/atoms/AppBadge.vue'
import ThemeSwitcher from '@/components/molecules/ThemeSwitcher.vue'
import AccountWizardModal from '@/components/molecules/AccountWizardModal.vue'
import type { MailRule, MailTemplate, PublicUser, Signature, Tag } from '@/types'

type SectionKey =
  | 'accounts'
  | 'appearance'
  | 'nav'
  | 'update'
  | 'tags'
  | 'signatures'
  | 'templates'
  | 'rules'
  | 'oauth'
  | 'sync'
  | 'tracking'
  | 'ai'
  | 'users'
  | 'backup'

interface MenuItem {
  key: SectionKey
  label: string
  icon: typeof Mail
  summary: string
  iconTone: string
}

const router = useRouter()
const auth = useAuthStore()
const mail = useMailStore()
const nav = useNavStore()
const theme = useThemeStore()
const toast = useToastStore()

const activeSection = ref<SectionKey>('accounts')
const mobileDetailOpen = ref(false)
const creatingIn = ref<SectionKey | null>(null)

const themeLabel = computed(() =>
  theme.mode === 'light' ? '浅色' : theme.mode === 'dark' ? '暗色' : '跟随系统',
)

const userInitial = computed(() => {
  const name = (auth.user?.display_name || auth.user?.username || 'U').trim()
  return name.slice(0, 1).toUpperCase()
})

const oauthConfiguredCount = computed(
  () =>
    Number(Boolean(oauthCfg.value.outlook.client_id.trim())) +
    Number(Boolean(oauthCfg.value.gmail.client_id.trim())),
)

const menuGroups = computed<{ title: string; items: MenuItem[] }[]>(() => {
  const groups: { title: string; items: MenuItem[] }[] = [
    {
      title: '常用设置',
      items: [
        {
          key: 'accounts',
          label: '邮箱账号',
          icon: Mail,
          summary: mail.accounts.length ? `${mail.accounts.length} 个` : '未绑定',
          iconTone: 'bg-blue-500/12 text-blue-600 dark:text-blue-400',
        },
        {
          key: 'appearance',
          label: '外观主题',
          icon: Palette,
          summary: themeLabel.value,
          iconTone: 'bg-violet-500/12 text-violet-600 dark:text-violet-400',
        },
        {
          key: 'nav',
          label: '导航栏模块',
          icon: LayoutGrid,
          summary: `${nav.visibleNavItems.length} 项`,
          iconTone: 'bg-sky-500/12 text-sky-600 dark:text-sky-400',
        },
        {
          key: 'update',
          label: '应用更新',
          icon: Download,
          summary: hasUpdate.value ? '发现新版本' : `v${APP_VERSION}`,
          iconTone: hasUpdate.value
            ? 'bg-accent text-white'
            : 'bg-teal-500/12 text-teal-600 dark:text-teal-400',
        },
      ],
    },
    {
      title: '邮件偏好',
      items: [
        {
          key: 'tags',
          label: '邮件标签',
          icon: TagIcon,
          summary: `${tags.value.length} 个`,
          iconTone: 'bg-amber-500/12 text-amber-600 dark:text-amber-400',
        },
        {
          key: 'signatures',
          label: '邮件签名',
          icon: PenLine,
          summary: `${signatures.value.length} 个`,
          iconTone: 'bg-emerald-500/12 text-emerald-600 dark:text-emerald-400',
        },
        {
          key: 'templates',
          label: '邮件模板',
          icon: FileText,
          summary: `${templates.value.length} 个`,
          iconTone: 'bg-indigo-500/12 text-indigo-600 dark:text-indigo-400',
        },
        {
          key: 'rules',
          label: '自动收信规则',
          icon: SlidersHorizontal,
          summary: `${rules.value.length} 条`,
          iconTone: 'bg-cyan-500/12 text-cyan-600 dark:text-cyan-400',
        },
      ],
    },
  ]

  if (isAdmin.value) {
    groups.push({
      title: '系统管理（管理员）',
      items: [
        {
          key: 'oauth',
          label: 'OAuth2 平台凭据',
          icon: KeyRound,
          summary: `${oauthConfiguredCount.value}/2`,
          iconTone: 'bg-blue-500/12 text-blue-600 dark:text-blue-400',
        },
        {
          key: 'sync',
          label: '自动收信频率',
          icon: RefreshCw,
          summary: Number(syncInterval.value) > 0 ? `${syncInterval.value} 分钟` : '已关闭',
          iconTone: 'bg-emerald-500/12 text-emerald-600 dark:text-emerald-400',
        },
        {
          key: 'tracking',
          label: '邮件追踪配置',
          icon: Activity,
          summary: trackerCfg.value.enabled ? '已启用' : '已关闭',
          iconTone: 'bg-orange-500/12 text-orange-600 dark:text-orange-400',
        },
        {
          key: 'ai',
          label: 'AI / LLM 配置',
          icon: Sparkles,
          summary: aiCfg.value.has_llm_api_key ? aiCfg.value.llm_model : '离线助手',
          iconTone: 'bg-fuchsia-500/12 text-fuchsia-600 dark:text-fuchsia-400',
        },
        {
          key: 'users',
          label: '团队成员管理',
          icon: Users,
          summary: `${users.value.length} 人`,
          iconTone: 'bg-slate-500/12 text-slate-600 dark:text-slate-300',
        },
        {
          key: 'backup',
          label: '数据备份与还原',
          icon: Database,
          summary: 'ZIP',
          iconTone: 'bg-rose-500/12 text-rose-600 dark:text-rose-400',
        },
      ],
    })
  }
  return groups
})

const activeMeta = computed<MenuItem>(() => {
  for (const g of menuGroups.value) {
    const found = g.items.find((i) => i.key === activeSection.value)
    if (found) return found
  }
  return menuGroups.value[0].items[0]
})

const detailHistory = useMobileBackHistory(() => {
  mobileDetailOpen.value = false
  creatingIn.value = null
})

function openSection(key: SectionKey) {
  if (!mobileDetailOpen.value) detailHistory.push()
  activeSection.value = key
  creatingIn.value = null
  mobileDetailOpen.value = true
}

function closeMobileDetail() {
  mobileDetailOpen.value = false
  creatingIn.value = null
  detailHistory.pop()
}

// Mobile right-swipe on detail subpage returns smoothly to the grouped settings menu.
const detailDragging = ref(false)
const detailDragX = ref(0)

const detailHomeStyle = computed(() => {
  if (!detailDragging.value) return undefined
  const progress = Math.min(1, detailDragX.value / Math.max(1, window.innerWidth))
  return { transform: `translate3d(${Math.round(-32 * (1 - progress))}px, 0, 0)` }
})

const detailPanelStyle = computed(() =>
  detailDragging.value ? { transform: `translate3d(${detailDragX.value}px, 0, 0)` } : undefined,
)

function resetDetailSwipe() {
  detailDragging.value = false
  detailDragX.value = 0
}

const detailSwipe = useHorizontalSwipe({
  canStart: (dx) => window.innerWidth < 768 && mobileDetailOpen.value && dx > 0,
  onMove: (dx) => {
    detailDragging.value = true
    detailDragX.value = Math.max(0, Math.min(window.innerWidth, dx))
  },
  onEnd: (dx, vx) => {
    const shouldClose = dx > 76 || (vx > 0.45 && dx > 30)
    resetDetailSwipe()
    if (shouldClose) closeMobileDetail()
  },
  onCancel: resetDetailSwipe,
})

function toggleCreate(key: SectionKey) {
  creatingIn.value = creatingIn.value === key ? null : key
}

async function handleLogout() {
  if (!window.confirm('确定退出当前登录账号吗？')) return
  await auth.logout()
  router.push('/login')
}

async function handleCheckUpdate() {
  try {
    const res = await checkForAppUpdate()
    if (res.hasUpdate) {
      toast.info(`发现新版本 v${res.serverVersion}（${res.serverBuildId}），可点击强制更新`)
    } else {
      toast.success('当前已是最新版本')
    }
  } catch (e) {
    toast.error((e as Error).message || '检查更新失败')
  }
}

async function runNavAction(fn: () => Promise<void>) {
  try {
    await fn()
  } catch (e) {
    toast.error((e as Error).message)
  }
}

const isAdmin = computed(() => auth.user?.role === 'admin')
const wizardOpen = ref(false)
const editingAccId = ref<string | null>(null)
const syncInterval = ref(5)
const users = ref<PublicUser[]>([])

const tags = ref<Tag[]>([])
const newTag = ref({ name: '', color: '#2563EB' })

const signatures = ref<Signature[]>([])
const newSig = ref({ name: '', html_body: '', is_default: false })

const templates = ref<MailTemplate[]>([])
const newTpl = ref({ name: '', subject: '', html_body: '' })

const rules = ref<MailRule[]>([])
const newRule = ref({ name: '', field: 'subject', op: 'contains', value: '', action: 'mark_read', target_id: '' })

const trackerCfg = ref({
  enabled: true,
  base_url: '',
  self_open_grace_secs: 60,
  api_token: '',
  signing_secret: '',
  has_api_token: false,
  has_signing_secret: false,
})
const aiCfg = ref({
  mcp_enabled: false,
  llm_base_url: '',
  llm_model: 'gpt-4o-mini',
  llm_api_key: '',
  has_llm_api_key: false,
})
const oauthCfg = ref({
  redirect_uri: '',
  outlook: { client_id: '', client_secret: '', has_client_secret: false },
  gmail: { client_id: '', client_secret: '', has_client_secret: false },
})

async function load() {
  const [s, tg, sg, tp, rl] = await Promise.all([
    api.get<{ auto_sync_interval_mins: number }>('/api/settings'),
    api.get<{ tags: Tag[] }>('/api/tags'),
    api.get<{ items: Signature[] }>('/api/signatures'),
    api.get<{ items: MailTemplate[] }>('/api/templates'),
    api.get<{ rules: MailRule[] }>('/api/rules'),
  ])
  syncInterval.value = s.auto_sync_interval_mins
  tags.value = tg.tags
  signatures.value = sg.items
  templates.value = tp.items
  rules.value = rl.rules

  if (isAdmin.value) {
    const [u, tr, ai, oa] = await Promise.all([
      api.get<{ users: PublicUser[] }>('/api/users'),
      api.get<{
        enabled: boolean
        base_url: string
        self_open_grace_secs: number
        has_api_token: boolean
        has_signing_secret: boolean
      }>('/api/tracking/config'),
      api.get<{
        mcp_enabled: boolean
        llm_base_url: string
        llm_model: string
        has_llm_api_key: boolean
      }>('/api/ai/settings'),
      api.get<{
        redirect_uri: string
        outlook: { client_id: string; has_client_secret: boolean }
        gmail: { client_id: string; has_client_secret: boolean }
      }>('/api/oauth/settings'),
    ])
    users.value = u.users
    trackerCfg.value = { ...trackerCfg.value, ...tr, api_token: '', signing_secret: '' }
    aiCfg.value = { ...aiCfg.value, ...ai, llm_api_key: '' }
    oauthCfg.value = {
      redirect_uri: oa.redirect_uri,
      outlook: { ...oa.outlook, client_secret: '' },
      gmail: { ...oa.gmail, client_secret: '' },
    }
  }
}

async function saveSync() {
  await api.put('/api/settings', { auto_sync_interval_mins: Number(syncInterval.value) })
  toast.success('同步设置已保存')
}

async function deleteAccount(id: string) {
  if (!window.confirm('确定删除该邮箱账号及其本地邮件吗？')) return
  await api.del(`/api/accounts/${id}`)
  mail.clearCaches()
  await mail.loadAccounts()
  toast.success('账号已删除')
}

async function addTag() {
  if (!newTag.value.name.trim()) return
  await api.post('/api/tags', { id: '', name: newTag.value.name.trim(), color: newTag.value.color })
  newTag.value = { name: '', color: '#2563EB' }
  creatingIn.value = null
  await Promise.all([load(), mail.loadTags()])
  toast.success('标签已添加')
}

async function removeTag(id: string) {
  await api.del(`/api/tags/${id}`)
  await Promise.all([load(), mail.loadTags()])
}

async function addSignature() {
  if (!newSig.value.name.trim()) return
  await api.post('/api/signatures', {
    id: '',
    account_id: null,
    name: newSig.value.name.trim(),
    html_body: newSig.value.html_body,
    is_default: newSig.value.is_default,
  })
  newSig.value = { name: '', html_body: '', is_default: false }
  creatingIn.value = null
  const res = await api.get<{ items: Signature[] }>('/api/signatures')
  signatures.value = res.items
  mail.signatures = res.items
  toast.success('签名已保存')
}

async function setDefaultSig(id: string) {
  await api.post(`/api/signatures/${id}/default`)
  const res = await api.get<{ items: Signature[] }>('/api/signatures')
  signatures.value = res.items
  mail.signatures = res.items
}

async function removeSignature(id: string) {
  await api.del(`/api/signatures/${id}`)
  const res = await api.get<{ items: Signature[] }>('/api/signatures')
  signatures.value = res.items
  mail.signatures = res.items
}

async function addTemplate() {
  if (!newTpl.value.name.trim()) return
  await api.post('/api/templates', { id: '', ...newTpl.value })
  newTpl.value = { name: '', subject: '', html_body: '' }
  creatingIn.value = null
  const res = await api.get<{ items: MailTemplate[] }>('/api/templates')
  templates.value = res.items
  mail.templates = res.items
  toast.success('模板已保存')
}

async function removeTemplate(id: string) {
  await api.del(`/api/templates/${id}`)
  const res = await api.get<{ items: MailTemplate[] }>('/api/templates')
  templates.value = res.items
  mail.templates = res.items
}

async function addRule() {
  if (!newRule.value.name.trim() || !newRule.value.value.trim()) return
  let action: unknown = newRule.value.action
  if (newRule.value.action === 'add_tag') action = { add_tag: newRule.value.target_id }
  if (newRule.value.action === 'move_to_folder') action = { move_to_folder: newRule.value.target_id }
  await api.post('/api/rules', {
    id: '',
    name: newRule.value.name.trim(),
    account_id: null,
    mode: 'any',
    conditions: [{ field: newRule.value.field, op: newRule.value.op, value: newRule.value.value.trim() }],
    actions: [action],
    enabled: true,
    priority: 10,
  })
  newRule.value = { name: '', field: 'subject', op: 'contains', value: '', action: 'mark_read', target_id: '' }
  creatingIn.value = null
  await load()
  toast.success('规则已创建')
}

async function toggleRule(r: MailRule) {
  await api.patch(`/api/rules/${r.id}/enabled`, { enabled: !r.enabled })
  r.enabled = !r.enabled
}

async function removeRule(id: string) {
  await api.del(`/api/rules/${id}`)
  await load()
}

async function runRulesNow() {
  const firstInbox = mail.allFoldersFlat().find((f) => f.role === 'inbox')
  if (!firstInbox) return toast.error('暂无收件箱可执行规则')
  const res = await api.post<{ evaluated_messages: number; matched_rules: number; executed_actions: number }>(
    '/api/rules/run',
    { folder_id: firstInbox.id },
  )
  toast.success(`已评估 ${res.evaluated_messages} 封，命中 ${res.matched_rules} 次规则，执行 ${res.executed_actions} 个动作`)
  mail.clearCaches()
  await mail.loadMessages()
}

async function saveTrackerCfg() {
  try {
    await api.put('/api/tracking/config', {
      enabled: trackerCfg.value.enabled,
      base_url: trackerCfg.value.base_url,
      self_open_grace_secs: Number(trackerCfg.value.self_open_grace_secs),
      api_token: trackerCfg.value.api_token || undefined,
      signing_secret: trackerCfg.value.signing_secret || undefined,
    })
    toast.success('追踪配置已保存')
    await load()
  } catch (e) {
    toast.error((e as Error).message)
  }
}

async function saveAiCfg() {
  try {
    await api.put('/api/ai/settings', {
      llm_base_url: aiCfg.value.llm_base_url,
      llm_model: aiCfg.value.llm_model,
      llm_api_key: aiCfg.value.llm_api_key || undefined,
    })
    toast.success('AI / LLM 配置已保存')
    await load()
  } catch (e) {
    toast.error((e as Error).message)
  }
}

async function copyOAuthRedirectUri() {
  const uri = oauthCfg.value.redirect_uri || mail.oauthRedirectUri
  if (!uri) return
  try {
    await navigator.clipboard.writeText(uri)
    toast.success('回调地址已复制')
  } catch {
    toast.error('复制失败，请手动选中复制')
  }
}

async function saveOAuthCfg() {
  try {
    await api.put('/api/oauth/settings', {
      outlook: {
        client_id: oauthCfg.value.outlook.client_id.trim(),
        client_secret: oauthCfg.value.outlook.client_secret.trim() || undefined,
      },
      gmail: {
        client_id: oauthCfg.value.gmail.client_id.trim(),
        client_secret: oauthCfg.value.gmail.client_secret.trim() || undefined,
      },
    })
    toast.success('邮箱 OAuth2 平台凭据已保存')
    await Promise.all([load(), mail.loadPresets()])
  } catch (e) {
    toast.error((e as Error).message)
  }
}

async function toggleUserRole(u: PublicUser) {
  try {
    const nextRole = u.role === 'admin' ? 'member' : 'admin'
    await api.patch(`/api/users/${u.id}`, { role: nextRole })
    load()
  } catch (e) {
    toast.error((e as Error).message)
  }
}

async function toggleUserDisabled(u: PublicUser) {
  try {
    await api.patch(`/api/users/${u.id}`, { disabled: !u.disabled })
    load()
  } catch (e) {
    toast.error((e as Error).message)
  }
}

async function restoreBackup(e: Event) {
  const f = (e.target as HTMLInputElement).files?.[0]
  if (!f) return
  if (!window.confirm('还原备份将覆盖当前数据库，是否继续？')) return
  const fd = new FormData()
  fd.append('file', f)
  try {
    const res = await api.post<{ message: string }>('/api/backup/restore', fd)
    toast.success(res.message)
  } catch (err) {
    toast.error((err as Error).message)
  }
}

onMounted(load)
</script>

<template>
  <div class="relative h-full flex bg-surface-0 overflow-hidden">
    <!-- Left Rail / Mobile Settings Home: Grouped Menu (no stacked forms) -->
    <aside
      class="relative z-10 md:static md:z-auto w-full md:w-72 shrink-0 h-full overflow-y-auto overscroll-y-contain bg-surface-0 md:bg-surface-2 md:hairline-r px-4 py-4 md:p-3 space-y-4 md:transition-none md:transform-none"
      :class="[
        detailDragging ? '' : 'pane-slide',
        mobileDetailOpen
          ? '-translate-x-8 opacity-90 pointer-events-none md:translate-x-0 md:opacity-100 md:pointer-events-auto'
          : 'translate-x-0 opacity-100',
      ]"
      :style="detailHomeStyle"
    >
      <div class="flex items-center justify-between px-1">
        <h1 class="text-xl md:text-base font-semibold text-ink-primary">设置</h1>
      </div>

      <!-- User Profile Card -->
      <div class="bg-surface-1 rounded-outer hairline p-3.5 flex items-center gap-3">
        <div class="w-10 h-10 rounded-full bg-accent-soft text-accent font-semibold text-sm flex items-center justify-center shrink-0">
          {{ userInitial }}
        </div>
        <div class="min-w-0 flex-1">
          <div class="text-sm font-semibold text-ink-primary truncate">
            {{ auth.user?.display_name || auth.user?.username }}
          </div>
          <div class="text-xs text-ink-muted truncate">
            {{ auth.user?.email || auth.user?.username }}
          </div>
        </div>
        <AppBadge :tone="isAdmin ? 'blue' : 'neutral'" class="shrink-0">
          {{ isAdmin ? '管理员' : '成员' }}
        </AppBadge>
      </div>

      <!-- Grouped Menu Sections -->
      <div v-for="group in menuGroups" :key="group.title" class="space-y-1.5">
        <div class="px-1.5 text-[11px] font-medium text-ink-muted">
          {{ group.title }}
        </div>
        <div class="bg-surface-1 rounded-outer hairline divide-y divide-[var(--border-hairline)] overflow-hidden">
          <button
            v-for="item in group.items"
            :key="item.key"
            type="button"
            class="w-full min-h-[46px] px-3 py-2.5 flex items-center gap-3 text-left transition-[background-color,color,transform] duration-150 hover:bg-surface-2 active:bg-surface-3 active:scale-[0.99]"
            :class="
              activeSection === item.key
                ? 'md:bg-accent-soft/80 md:text-accent'
                : 'text-ink-primary'
            "
            @click="openSection(item.key)"
          >
            <span
              class="w-7 h-7 rounded-inner flex items-center justify-center shrink-0"
              :class="item.iconTone"
            >
              <component :is="item.icon" :size="15" />
            </span>
            <span class="text-sm font-medium flex-1 truncate">{{ item.label }}</span>
            <span
              v-if="item.key === 'update' && hasUpdate"
              class="w-2 h-2 rounded-full bg-accent shrink-0"
            />
            <span
              class="text-xs tabular-nums shrink-0 max-w-[110px] truncate"
              :class="item.key === 'update' && hasUpdate ? 'text-accent font-medium' : 'text-ink-muted'"
            >
              {{ item.summary }}
            </span>
            <ChevronRight :size="15" class="text-ink-muted/70 shrink-0 md:hidden" />
          </button>
        </div>
      </div>

      <!-- Mobile Sign Out -->
      <div class="md:hidden pt-1 pb-2">
        <button
          type="button"
          class="w-full min-h-[46px] bg-surface-1 rounded-outer hairline text-sm font-medium text-red-600 dark:text-red-400 flex items-center justify-center gap-2 transition-[background-color,transform] duration-150 active:bg-surface-3 active:scale-[0.99]"
          @click="handleLogout"
        >
          <LogOut :size="15" />
          退出登录
        </button>
      </div>
    </aside>

    <!-- Right Detail / Mobile Drill-Down Subpage -->
    <section
      class="absolute inset-0 z-20 md:static md:z-auto flex-1 min-w-0 h-full flex flex-col bg-surface-0 overflow-hidden will-change-transform md:transition-none md:transform-none"
      :class="[
        detailDragging ? '' : 'pane-slide',
        mobileDetailOpen
          ? 'translate-x-0 opacity-100 shadow-2xl md:shadow-none pointer-events-auto'
          : 'translate-x-full opacity-95 pointer-events-none md:translate-x-0 md:opacity-100 md:pointer-events-auto',
      ]"
      :style="detailPanelStyle"
      @touchstart.passive="detailSwipe.onTouchStart"
      @touchmove="detailSwipe.onTouchMove"
      @touchend.passive="detailSwipe.onTouchEnd"
      @touchcancel.passive="detailSwipe.onTouchCancel"
    >
      <!-- Sticky Subpage Header -->
      <header class="shrink-0 h-13 min-h-[52px] px-3 md:px-6 bg-surface-1 hairline-b flex items-center justify-between gap-2">
        <div class="flex items-center gap-1 min-w-0">
          <button
            type="button"
            class="md:hidden inline-flex items-center gap-0.5 min-h-[36px] px-2 -ml-1 rounded-inner text-sm font-medium text-accent active:bg-surface-3 active:scale-95 transition-[background-color,transform] duration-150 shrink-0"
            @click="closeMobileDetail"
          >
            <ChevronLeft :size="18" />
            设置
          </button>
          <h2 class="text-sm md:text-base font-semibold text-ink-primary truncate">
            {{ activeMeta.label }}
          </h2>
        </div>

        <div class="flex items-center gap-1.5 shrink-0">
          <AppButton
            v-if="activeSection === 'accounts'"
            size="sm"
            variant="primary"
            @click="editingAccId = null; wizardOpen = true"
          >
            <Plus :size="14" />
            添加账号
          </AppButton>
          <AppButton
            v-else-if="activeSection === 'nav'"
            size="sm"
            variant="ghost"
            @click="runNavAction(() => nav.resetNavTabs())"
          >
            恢复默认
          </AppButton>
          <AppButton
            v-else-if="
              activeSection === 'tags' ||
              activeSection === 'signatures' ||
              activeSection === 'templates' ||
              activeSection === 'rules'
            "
            size="sm"
            :variant="creatingIn === activeSection ? 'ghost' : 'primary'"
            @click="toggleCreate(activeSection)"
          >
            <template v-if="creatingIn === activeSection">取消</template>
            <template v-else><Plus :size="14" />新增</template>
          </AppButton>
        </div>
      </header>

      <!-- Focused Subpage Content -->
      <div class="flex-1 overflow-y-auto overscroll-y-contain p-4 md:p-6">
        <div class="max-w-2xl mx-auto">
          <Transition name="fade-up" mode="out-in">
            <!-- Accounts -->
            <div v-if="activeSection === 'accounts'" key="accounts" class="space-y-3">
              <div
                v-if="mail.accounts.length === 0"
                class="bg-surface-1 rounded-outer hairline p-8 text-center space-y-3"
              >
                <p class="text-sm text-ink-muted">尚未绑定任何邮箱账号</p>
                <AppButton
                  size="sm"
                  variant="primary"
                  @click="editingAccId = null; wizardOpen = true"
                >
                  添加邮箱账号
                </AppButton>
              </div>
              <div
                v-else
                class="bg-surface-1 rounded-outer hairline divide-y divide-[var(--border-hairline)] overflow-hidden"
              >
                <div
                  v-for="acc in mail.accounts"
                  :key="acc.id"
                  class="px-4 py-3 flex items-center justify-between gap-3"
                >
                  <div class="min-w-0">
                    <div class="text-sm font-medium text-ink-primary truncate">{{ acc.name }}</div>
                    <div class="text-xs text-ink-muted truncate mt-0.5">
                      {{ acc.email }} · {{ acc.protocol.toUpperCase() }}
                    </div>
                  </div>
                  <div class="flex items-center gap-1.5 shrink-0">
                    <AppButton size="sm" @click="editingAccId = acc.id; wizardOpen = true">
                      编辑
                    </AppButton>
                    <AppButton size="sm" variant="ghost" @click="deleteAccount(acc.id)">
                      删除
                    </AppButton>
                  </div>
                </div>
              </div>
            </div>

            <!-- Appearance -->
            <div v-else-if="activeSection === 'appearance'" key="appearance" class="space-y-3">
              <div class="bg-surface-1 rounded-outer hairline p-5 space-y-3">
                <div class="space-y-0.5">
                  <div class="text-sm font-medium text-ink-primary">界面配色</div>
                  <p class="text-xs text-ink-muted">切换浅色、暗色或自动跟随系统外观。</p>
                </div>
                <ThemeSwitcher />
              </div>
            </div>

            <!-- Nav Customization -->
            <div v-else-if="activeSection === 'nav'" key="nav" class="space-y-4">
              <p class="text-xs text-ink-muted px-1">
                自由显示、隐藏或调整顺序（桌面端左侧与移动端底部同步生效，邮箱与设置固定保留，共 {{ MIN_NAV_TABS }}–{{ MAX_NAV_TABS }} 项）。
              </p>

              <div class="space-y-1.5">
                <div class="text-xs font-medium text-ink-muted px-1">显示中的模块</div>
                <div class="bg-surface-1 rounded-outer hairline divide-y divide-[var(--border-hairline)] overflow-hidden text-sm">
                  <div
                    v-for="(item, idx) in nav.visibleNavItems"
                    :key="item.key"
                    class="px-3.5 py-2.5 flex items-center justify-between gap-2"
                  >
                    <div class="flex items-center gap-2 min-w-0">
                      <component :is="item.icon" :size="16" class="text-ink-secondary shrink-0" />
                      <span class="truncate">{{ item.label }}</span>
                      <AppBadge v-if="item.required" tone="blue">固定</AppBadge>
                    </div>
                    <div class="flex items-center gap-1 shrink-0">
                      <AppButton
                        size="sm"
                        variant="ghost"
                        :disabled="idx === 0"
                        @click="runNavAction(() => nav.moveTab(item.key as NavTabKey, -1))"
                      >
                        上移
                      </AppButton>
                      <AppButton
                        size="sm"
                        variant="ghost"
                        :disabled="idx === nav.visibleNavItems.length - 1"
                        @click="runNavAction(() => nav.moveTab(item.key as NavTabKey, 1))"
                      >
                        下移
                      </AppButton>
                      <AppButton
                        v-if="!item.required"
                        size="sm"
                        variant="ghost"
                        :disabled="nav.visibleNavItems.length <= MIN_NAV_TABS"
                        @click="runNavAction(() => nav.removeTab(item.key as NavTabKey))"
                      >
                        隐藏
                      </AppButton>
                    </div>
                  </div>
                </div>
              </div>

              <div v-if="nav.hiddenNavItems.length" class="space-y-1.5">
                <div class="text-xs font-medium text-ink-muted px-1">已隐藏模块</div>
                <div class="bg-surface-1 rounded-outer hairline divide-y divide-[var(--border-hairline)] overflow-hidden text-sm">
                  <div
                    v-for="item in nav.hiddenNavItems"
                    :key="item.key"
                    class="px-3.5 py-2.5 flex items-center justify-between gap-2"
                  >
                    <div class="flex items-center gap-2 min-w-0">
                      <component :is="item.icon" :size="16" class="text-ink-muted shrink-0" />
                      <span class="truncate text-ink-secondary">{{ item.label }}</span>
                    </div>
                    <div class="flex items-center gap-2 shrink-0">
                      <router-link :to="item.to" class="text-xs text-accent hover:underline px-2 py-1">
                        打开
                      </router-link>
                      <AppButton
                        size="sm"
                        :disabled="nav.visibleNavItems.length >= MAX_NAV_TABS"
                        @click="runNavAction(() => nav.addTab(item.key as NavTabKey))"
                      >
                        显示
                      </AppButton>
                    </div>
                  </div>
                </div>
              </div>
            </div>

            <!-- App Update / Force Reload -->
            <div v-else-if="activeSection === 'update'" key="update" class="space-y-4">
              <div class="bg-surface-1 rounded-outer hairline divide-y divide-[var(--border-hairline)] text-sm">
                <div class="px-4 py-3 flex items-center justify-between gap-2">
                  <span class="text-ink-secondary">当前状态</span>
                  <AppBadge :tone="hasUpdate ? 'blue' : 'green'">
                    {{ hasUpdate ? '发现新版本' : '已是最新' }}
                  </AppBadge>
                </div>
                <div class="px-4 py-3 flex items-center justify-between gap-2">
                  <span class="text-ink-secondary">当前版本</span>
                  <span class="font-mono text-xs text-ink-primary tabular-nums">
                    v{{ APP_VERSION }} · {{ APP_BUILD_ID }}
                  </span>
                </div>
                <div class="px-4 py-3 flex items-center justify-between gap-2">
                  <span class="text-ink-secondary">服务端版本</span>
                  <span class="font-mono text-xs text-ink-primary tabular-nums">
                    v{{ latestVersion }} · {{ latestBuildId }}
                  </span>
                </div>
              </div>

              <div class="bg-surface-1 rounded-outer hairline p-4 space-y-3">
                <p class="text-xs text-ink-muted leading-relaxed">
                  移动端添加到主屏幕（PWA）后不会自动刷新页面。「强制更新」会注销旧的 Service Worker、清空本地离线资源缓存并立即重载最新版，<strong>不会退出当前登录账号</strong>。
                </p>
                <div class="flex flex-col sm:flex-row gap-2">
                  <AppButton
                    variant="secondary"
                    :loading="checkingUpdate"
                    class="w-full sm:w-auto"
                    @click="handleCheckUpdate"
                  >
                    检查更新
                  </AppButton>
                  <AppButton
                    variant="primary"
                    :loading="updatingApp"
                    class="w-full sm:w-auto"
                    @click="forceUpdateApp"
                  >
                    <RefreshCw :size="14" />
                    强制更新（清除缓存并重载）
                  </AppButton>
                </div>
              </div>
            </div>

            <!-- Tags -->
            <div v-else-if="activeSection === 'tags'" key="tags" class="space-y-4">
              <Transition name="fade-up">
                <div v-if="creatingIn === 'tags'" class="bg-surface-1 rounded-outer hairline p-4 space-y-3">
                  <div class="text-xs font-semibold text-ink-primary">新增标签</div>
                  <div class="flex items-center gap-2">
                    <AppInput v-model="newTag.name" placeholder="标签名称" class="flex-1" />
                    <input
                      v-model="newTag.color"
                      type="color"
                      class="w-9 h-9 rounded-inner hairline cursor-pointer shrink-0"
                    />
                  </div>
                  <div class="flex justify-end">
                    <AppButton size="sm" variant="primary" @click="addTag">保存标签</AppButton>
                  </div>
                </div>
              </Transition>

              <div
                v-if="tags.length === 0"
                class="bg-surface-1 rounded-outer hairline p-8 text-center text-sm text-ink-muted"
              >
                暂无标签，点击右上角「新增」创建。
              </div>
              <div
                v-else
                class="bg-surface-1 rounded-outer hairline divide-y divide-[var(--border-hairline)] overflow-hidden"
              >
                <div
                  v-for="t in tags"
                  :key="t.id"
                  class="px-4 py-3 flex items-center justify-between gap-2"
                >
                  <div class="flex items-center gap-2.5 min-w-0">
                    <span class="w-3 h-3 rounded-full shrink-0" :style="{ backgroundColor: t.color }" />
                    <span class="text-sm text-ink-primary truncate">{{ t.name }}</span>
                  </div>
                  <AppButton size="sm" variant="ghost" @click="removeTag(t.id)">删除</AppButton>
                </div>
              </div>
            </div>

            <!-- Signatures -->
            <div v-else-if="activeSection === 'signatures'" key="signatures" class="space-y-4">
              <Transition name="fade-up">
                <div v-if="creatingIn === 'signatures'" class="bg-surface-1 rounded-outer hairline p-4 space-y-3">
                  <div class="text-xs font-semibold text-ink-primary">新建签名</div>
                  <div class="space-y-2.5">
                    <label class="block space-y-1">
                      <span class="text-xs text-ink-muted">签名名称</span>
                      <AppInput v-model="newSig.name" placeholder="例如：工作签名" class="w-full" />
                    </label>
                    <label class="block space-y-1">
                      <span class="text-xs text-ink-muted">签名内容（支持 HTML）</span>
                      <textarea
                        v-model="newSig.html_body"
                        rows="3"
                        placeholder="签名正文内容"
                        class="w-full p-2.5 rounded-inner text-xs bg-surface-1 hairline input-focus"
                      />
                    </label>
                  </div>
                  <div class="flex justify-end">
                    <AppButton size="sm" variant="primary" @click="addSignature">保存签名</AppButton>
                  </div>
                </div>
              </Transition>

              <div
                v-if="signatures.length === 0"
                class="bg-surface-1 rounded-outer hairline p-8 text-center text-sm text-ink-muted"
              >
                暂无签名，点击右上角「新增」创建。
              </div>
              <div
                v-else
                class="bg-surface-1 rounded-outer hairline divide-y divide-[var(--border-hairline)] overflow-hidden text-sm"
              >
                <div
                  v-for="s in signatures"
                  :key="s.id"
                  class="px-4 py-3 flex items-center justify-between gap-2"
                >
                  <div class="min-w-0 flex items-center gap-2">
                    <span class="font-medium truncate">{{ s.name }}</span>
                    <AppBadge v-if="s.is_default" tone="blue">默认</AppBadge>
                  </div>
                  <div class="flex items-center gap-1 shrink-0">
                    <AppButton v-if="!s.is_default" size="sm" variant="ghost" @click="setDefaultSig(s.id)">
                      设为默认
                    </AppButton>
                    <AppButton size="sm" variant="ghost" @click="removeSignature(s.id)">删除</AppButton>
                  </div>
                </div>
              </div>
            </div>

            <!-- Templates -->
            <div v-else-if="activeSection === 'templates'" key="templates" class="space-y-4">
              <Transition name="fade-up">
                <div v-if="creatingIn === 'templates'" class="bg-surface-1 rounded-outer hairline p-4 space-y-3">
                  <div class="text-xs font-semibold text-ink-primary">新建模板</div>
                  <div class="space-y-2.5">
                    <label class="block space-y-1">
                      <span class="text-xs text-ink-muted">模板名称</span>
                      <AppInput v-model="newTpl.name" placeholder="例如：报价跟进" class="w-full" />
                    </label>
                    <label class="block space-y-1">
                      <span class="text-xs text-ink-muted">默认主题</span>
                      <AppInput v-model="newTpl.subject" placeholder="邮件主题" class="w-full" />
                    </label>
                    <label class="block space-y-1">
                      <span class="text-xs text-ink-muted">模板正文</span>
                      <textarea
                        v-model="newTpl.html_body"
                        rows="4"
                        placeholder="模板正文内容"
                        class="w-full p-2.5 rounded-inner text-xs bg-surface-1 hairline input-focus"
                      />
                    </label>
                  </div>
                  <div class="flex justify-end">
                    <AppButton size="sm" variant="primary" @click="addTemplate">保存模板</AppButton>
                  </div>
                </div>
              </Transition>

              <div
                v-if="templates.length === 0"
                class="bg-surface-1 rounded-outer hairline p-8 text-center text-sm text-ink-muted"
              >
                暂无模板，点击右上角「新增」创建。
              </div>
              <div
                v-else
                class="bg-surface-1 rounded-outer hairline divide-y divide-[var(--border-hairline)] overflow-hidden text-sm"
              >
                <div
                  v-for="tpl in templates"
                  :key="tpl.id"
                  class="px-4 py-3 flex items-center justify-between gap-2"
                >
                  <div class="min-w-0">
                    <div class="font-medium truncate">{{ tpl.name }}</div>
                    <div v-if="tpl.subject" class="text-xs text-ink-muted truncate mt-0.5">
                      {{ tpl.subject }}
                    </div>
                  </div>
                  <AppButton size="sm" variant="ghost" @click="removeTemplate(tpl.id)">删除</AppButton>
                </div>
              </div>
            </div>

            <!-- Rules -->
            <div v-else-if="activeSection === 'rules'" key="rules" class="space-y-4">
              <div class="bg-surface-1 rounded-outer hairline px-4 py-3 flex items-center justify-between gap-3">
                <span class="text-xs text-ink-muted">立即对当前收件箱应用所有已启用规则</span>
                <AppButton size="sm" @click="runRulesNow">立即执行</AppButton>
              </div>

              <Transition name="fade-up">
                <div v-if="creatingIn === 'rules'" class="bg-surface-1 rounded-outer hairline p-4 space-y-3">
                  <div class="text-xs font-semibold text-ink-primary">添加规则</div>
                  <div class="space-y-2.5">
                    <label class="block space-y-1">
                      <span class="text-xs text-ink-muted">规则名称</span>
                      <AppInput v-model="newRule.name" placeholder="例如：通知自动已读" class="w-full" />
                    </label>
                    <div class="grid grid-cols-2 gap-2">
                      <label class="block space-y-1">
                        <span class="text-xs text-ink-muted">匹配字段</span>
                        <select v-model="newRule.field" class="w-full h-9 px-2 rounded-inner text-xs bg-surface-1 hairline">
                          <option value="subject">主题</option>
                          <option value="from">发件人</option>
                          <option value="to">收件人</option>
                          <option value="body">正文</option>
                        </select>
                      </label>
                      <label class="block space-y-1">
                        <span class="text-xs text-ink-muted">条件</span>
                        <select v-model="newRule.op" class="w-full h-9 px-2 rounded-inner text-xs bg-surface-1 hairline">
                          <option value="contains">包含</option>
                          <option value="not_contains">不包含</option>
                          <option value="equals">等于</option>
                          <option value="starts_with">开头是</option>
                          <option value="ends_with">结尾是</option>
                        </select>
                      </label>
                    </div>
                    <label class="block space-y-1">
                      <span class="text-xs text-ink-muted">匹配关键字</span>
                      <AppInput v-model="newRule.value" placeholder="关键字" class="w-full" />
                    </label>
                    <label class="block space-y-1">
                      <span class="text-xs text-ink-muted">执行动作</span>
                      <select v-model="newRule.action" class="w-full h-9 px-2 rounded-inner text-xs bg-surface-1 hairline">
                        <option value="mark_read">标为已读</option>
                        <option value="mark_flagged">加旗标</option>
                        <option value="move_to_trash">移入废纸篓</option>
                        <option value="add_tag">加标签</option>
                        <option value="move_to_folder">移动到文件夹</option>
                      </select>
                    </label>
                    <label
                      v-if="newRule.action === 'add_tag' || newRule.action === 'move_to_folder'"
                      class="block space-y-1"
                    >
                      <span class="text-xs text-ink-muted">
                        {{ newRule.action === 'add_tag' ? '选择标签' : '目标文件夹' }}
                      </span>
                      <select
                        v-if="newRule.action === 'add_tag'"
                        v-model="newRule.target_id"
                        class="w-full h-9 px-2 rounded-inner text-xs bg-surface-1 hairline"
                      >
                        <option v-for="t in tags" :key="t.id" :value="t.id">{{ t.name }}</option>
                      </select>
                      <select
                        v-else
                        v-model="newRule.target_id"
                        class="w-full h-9 px-2 rounded-inner text-xs bg-surface-1 hairline"
                      >
                        <option v-for="f in mail.allFoldersFlat()" :key="f.id" :value="f.id">{{ f.name }}</option>
                      </select>
                    </label>
                  </div>
                  <div class="flex justify-end">
                    <AppButton size="sm" variant="primary" @click="addRule">保存规则</AppButton>
                  </div>
                </div>
              </Transition>

              <div
                v-if="rules.length === 0"
                class="bg-surface-1 rounded-outer hairline p-8 text-center text-sm text-ink-muted"
              >
                暂无规则，点击右上角「新增」创建。
              </div>
              <div
                v-else
                class="bg-surface-1 rounded-outer hairline divide-y divide-[var(--border-hairline)] overflow-hidden text-sm"
              >
                <div
                  v-for="r in rules"
                  :key="r.id"
                  class="px-4 py-3 flex items-center justify-between gap-2"
                >
                  <div class="min-w-0 flex items-center gap-2">
                    <span class="font-medium truncate">{{ r.name }}</span>
                    <AppBadge :tone="r.enabled ? 'green' : 'neutral'">
                      {{ r.enabled ? '已启用' : '已停用' }}
                    </AppBadge>
                  </div>
                  <div class="flex items-center gap-1 shrink-0">
                    <AppButton size="sm" variant="ghost" @click="toggleRule(r)">
                      {{ r.enabled ? '停用' : '启用' }}
                    </AppButton>
                    <AppButton size="sm" variant="ghost" @click="removeRule(r.id)">删除</AppButton>
                  </div>
                </div>
              </div>
            </div>

            <!-- OAuth2 Shared Credentials (Admin) -->
            <div v-else-if="activeSection === 'oauth' && isAdmin" key="oauth" class="space-y-4">
              <p class="text-xs text-ink-muted px-1">
                配置一次后，全站用户添加 Outlook / Live / Hotmail 与 Gmail 邮箱可直接一键授权（主密钥加密存储，不回显明文）。
              </p>

              <div class="bg-surface-1 rounded-outer hairline p-3.5 flex items-center justify-between gap-2 text-xs">
                <div class="min-w-0">
                  <div class="text-ink-muted mb-0.5">统一回调地址（Redirect URI）</div>
                  <div class="text-ink-primary break-all font-mono text-[11px]">
                    {{ oauthCfg.redirect_uri || mail.oauthRedirectUri }}
                  </div>
                </div>
                <button
                  type="button"
                  class="inline-flex items-center gap-1 text-accent hover:underline shrink-0 px-2 py-1"
                  @click="copyOAuthRedirectUri"
                >
                  <Copy :size="13" />
                  复制
                </button>
              </div>

              <div class="bg-surface-1 rounded-outer hairline p-4 space-y-3">
                <div class="flex items-center justify-between gap-2">
                  <span class="text-sm font-medium">Microsoft（Outlook / Live / 365）</span>
                  <AppBadge :tone="oauthCfg.outlook.client_id.trim() ? 'green' : 'neutral'">
                    {{ oauthCfg.outlook.client_id.trim() ? '已配置' : '未配置' }}
                  </AppBadge>
                </div>
                <label class="block space-y-1">
                  <span class="text-xs text-ink-muted">应用程序（客户端）ID</span>
                  <AppInput v-model="oauthCfg.outlook.client_id" placeholder="Microsoft Client ID" class="w-full" />
                </label>
                <label class="block space-y-1">
                  <span class="text-xs text-ink-muted">客户端密码值（Value）</span>
                  <AppInput
                    v-model="oauthCfg.outlook.client_secret"
                    type="password"
                    class="w-full"
                    :placeholder="oauthCfg.outlook.has_client_secret ? '密钥已加密保存（留空保留）' : 'Microsoft 客户端密码值'"
                  />
                </label>
              </div>

              <div class="bg-surface-1 rounded-outer hairline p-4 space-y-3">
                <div class="flex items-center justify-between gap-2">
                  <span class="text-sm font-medium">Google（Gmail / Workspace）</span>
                  <AppBadge :tone="oauthCfg.gmail.client_id.trim() ? 'green' : 'neutral'">
                    {{ oauthCfg.gmail.client_id.trim() ? '已配置' : '未配置' }}
                  </AppBadge>
                </div>
                <label class="block space-y-1">
                  <span class="text-xs text-ink-muted">Client ID</span>
                  <AppInput v-model="oauthCfg.gmail.client_id" placeholder="Google OAuth2 Client ID" class="w-full" />
                </label>
                <label class="block space-y-1">
                  <span class="text-xs text-ink-muted">Client Secret</span>
                  <AppInput
                    v-model="oauthCfg.gmail.client_secret"
                    type="password"
                    class="w-full"
                    :placeholder="oauthCfg.gmail.has_client_secret ? '密钥已加密保存（留空保留）' : 'Google Client Secret'"
                  />
                </label>
              </div>

              <div class="flex justify-end">
                <AppButton size="sm" variant="primary" @click="saveOAuthCfg">保存 OAuth2 凭据</AppButton>
              </div>
            </div>

            <!-- Auto Sync Interval (Admin) -->
            <div v-else-if="activeSection === 'sync' && isAdmin" key="sync" class="space-y-4">
              <div class="bg-surface-1 rounded-outer hairline p-4 space-y-3">
                <label class="block space-y-1.5">
                  <span class="text-sm font-medium text-ink-primary">轮询收信间隔（分钟）</span>
                  <p class="text-xs text-ink-muted">设为 0 表示关闭后台定时轮询（仍支持手动与下拉刷新收取）。</p>
                  <AppInput v-model="syncInterval" type="number" class="w-32" />
                </label>
                <div class="flex justify-end">
                  <AppButton size="sm" variant="primary" @click="saveSync">保存</AppButton>
                </div>
              </div>
            </div>

            <!-- Tracking Config (Admin) -->
            <div v-else-if="activeSection === 'tracking' && isAdmin" key="tracking" class="space-y-4">
              <div class="bg-surface-1 rounded-outer hairline p-4 space-y-3">
                <label class="flex items-center justify-between gap-3 py-1 cursor-pointer">
                  <span class="text-sm font-medium">启用邮件打开 / 点击追踪</span>
                  <input v-model="trackerCfg.enabled" type="checkbox" class="rounded w-4 h-4" />
                </label>
                <label class="block space-y-1">
                  <span class="text-xs text-ink-muted">公网追踪 Base URL</span>
                  <AppInput
                    v-model="trackerCfg.base_url"
                    placeholder="如 https://mail.example.com"
                    class="w-full"
                  />
                </label>
                <label class="block space-y-1">
                  <span class="text-xs text-ink-muted">自开忽略窗口（秒）</span>
                  <AppInput v-model="trackerCfg.self_open_grace_secs" type="number" class="w-full" />
                </label>
                <label class="block space-y-1">
                  <span class="text-xs text-ink-muted">HMAC 签名密钥</span>
                  <AppInput
                    v-model="trackerCfg.signing_secret"
                    type="password"
                    class="w-full"
                    :placeholder="trackerCfg.has_signing_secret ? 'HMAC 密钥已配置（留空保留）' : '留空保留现有密钥'"
                  />
                </label>
                <label class="block space-y-1">
                  <span class="text-xs text-ink-muted">外部 Tracker Token（内置可留空）</span>
                  <AppInput
                    v-model="trackerCfg.api_token"
                    type="password"
                    class="w-full"
                    :placeholder="trackerCfg.has_api_token ? '外部 Tracker Token 已配置（留空保留）' : '留空保留现有配置'"
                  />
                </label>
                <div class="flex justify-end pt-1">
                  <AppButton size="sm" variant="primary" @click="saveTrackerCfg">保存追踪配置</AppButton>
                </div>
              </div>
            </div>

            <!-- AI / LLM Config (Admin) -->
            <div v-else-if="activeSection === 'ai' && isAdmin" key="ai" class="space-y-4">
              <div class="bg-surface-1 rounded-outer hairline px-4 py-3 text-xs text-ink-muted">
                同进程 MCP HTTP 端点：{{
                  aiCfg.mcp_enabled
                    ? '已在 config.yaml 启用 (/mcp)'
                    : '未启用（可在 config.yaml 中开启 mcp.enabled）'
                }}
              </div>
              <div class="bg-surface-1 rounded-outer hairline p-4 space-y-3">
                <label class="block space-y-1">
                  <span class="text-xs text-ink-muted">OpenAI 兼容 API Base URL</span>
                  <AppInput v-model="aiCfg.llm_base_url" placeholder="例如：https://api.openai.com/v1" class="w-full" />
                </label>
                <label class="block space-y-1">
                  <span class="text-xs text-ink-muted">模型名称</span>
                  <AppInput v-model="aiCfg.llm_model" placeholder="例如：gpt-4o-mini" class="w-full" />
                </label>
                <label class="block space-y-1">
                  <span class="text-xs text-ink-muted">API Key</span>
                  <AppInput
                    v-model="aiCfg.llm_api_key"
                    type="password"
                    class="w-full"
                    :placeholder="aiCfg.has_llm_api_key ? 'API Key 已配置（留空保留）' : '留空则使用本地离线助手'"
                  />
                </label>
                <div class="flex justify-end pt-1">
                  <AppButton size="sm" variant="primary" @click="saveAiCfg">保存 AI 配置</AppButton>
                </div>
              </div>
            </div>

            <!-- Team Users (Admin) -->
            <div v-else-if="activeSection === 'users' && isAdmin" key="users" class="space-y-3">
              <div class="bg-surface-1 rounded-outer hairline divide-y divide-[var(--border-hairline)] overflow-hidden text-sm">
                <div
                  v-for="u in users"
                  :key="u.id"
                  class="px-4 py-3 flex flex-wrap items-center justify-between gap-2"
                >
                  <div class="min-w-0">
                    <div class="flex items-center gap-1.5 flex-wrap">
                      <span class="font-medium">{{ u.display_name }}</span>
                      <span class="text-xs text-ink-muted">({{ u.username }})</span>
                      <AppBadge :tone="u.role === 'admin' ? 'blue' : 'neutral'">{{ u.role }}</AppBadge>
                      <AppBadge v-if="u.disabled" tone="red">已禁用</AppBadge>
                    </div>
                    <div v-if="u.email" class="text-xs text-ink-muted truncate mt-0.5">{{ u.email }}</div>
                  </div>
                  <div v-if="u.id !== auth.user?.id" class="flex items-center gap-1 shrink-0">
                    <AppButton size="sm" variant="ghost" @click="toggleUserRole(u)">
                      {{ u.role === 'admin' ? '降为成员' : '设为管理员' }}
                    </AppButton>
                    <AppButton size="sm" variant="ghost" @click="toggleUserDisabled(u)">
                      {{ u.disabled ? '启用' : '禁用' }}
                    </AppButton>
                  </div>
                </div>
              </div>
            </div>

            <!-- Backup & Restore (Admin) -->
            <div v-else-if="activeSection === 'backup' && isAdmin" key="backup" class="space-y-4">
              <div class="bg-surface-1 rounded-outer hairline p-4 space-y-3">
                <p class="text-xs text-ink-muted leading-relaxed">
                  导出完整 SQLite 快照与去重附件为 ZIP；还原前执行 SHA-256 与路径安全校验。
                </p>
                <div class="flex flex-col sm:flex-row gap-2">
                  <a
                    href="/api/backup/export"
                    class="h-10 sm:h-9 px-4 rounded-inner text-sm font-medium bg-accent text-white hover:bg-accent-hover inline-flex items-center justify-center transition-[background-color,transform] duration-150 active:scale-[0.98]"
                  >
                    下载完整备份 ZIP
                  </a>
                  <label class="h-10 sm:h-9 px-4 rounded-inner text-sm font-medium bg-surface-2 hairline hover:bg-surface-3 inline-flex items-center justify-center cursor-pointer transition-[background-color,transform] duration-150 active:scale-[0.98]">
                    上传备份 ZIP 还原
                    <input type="file" accept=".zip" class="hidden" @change="restoreBackup" />
                  </label>
                </div>
              </div>
            </div>
          </Transition>
        </div>
      </div>
    </section>

    <AccountWizardModal
      :open="wizardOpen"
      :editing-account-id="editingAccId"
      @close="wizardOpen = false"
      @saved="mail.loadAccounts()"
    />
  </div>
</template>
