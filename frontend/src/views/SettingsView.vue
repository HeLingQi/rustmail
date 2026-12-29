<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { Copy } from 'lucide-vue-next'
import { api } from '@/api/client'
import { useAuthStore } from '@/stores/auth'
import { useMailStore } from '@/stores/mail'
import { MAX_NAV_TABS, MIN_NAV_TABS, type NavTabKey, useNavStore } from '@/stores/nav'
import { useToastStore } from '@/stores/toast'
import AppButton from '@/components/atoms/AppButton.vue'
import AppInput from '@/components/atoms/AppInput.vue'
import AppBadge from '@/components/atoms/AppBadge.vue'
import ThemeSwitcher from '@/components/molecules/ThemeSwitcher.vue'
import AccountWizardModal from '@/components/molecules/AccountWizardModal.vue'
import type { MailRule, MailTemplate, PublicUser, Signature, Tag } from '@/types'

const auth = useAuthStore()
const mail = useMailStore()
const nav = useNavStore()
const toast = useToastStore()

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
  await mail.loadAccounts()
  toast.success('账号已删除')
}

async function addTag() {
  if (!newTag.value.name.trim()) return
  await api.post('/api/tags', { id: '', name: newTag.value.name.trim(), color: newTag.value.color })
  newTag.value = { name: '', color: '#2563EB' }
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
  <div class="h-full overflow-y-auto p-6 space-y-5 max-w-4xl">
    <h1 class="text-lg font-semibold">系统设置</h1>

    <section class="bg-surface-1 rounded-outer hairline p-5 space-y-3">
      <h2 class="text-sm font-semibold">外观主题</h2>
      <ThemeSwitcher />
    </section>

    <section class="bg-surface-1 rounded-outer hairline p-5 space-y-3">
      <div class="flex items-center justify-between gap-2">
        <div>
          <h2 class="text-sm font-semibold">导航栏模块定制</h2>
          <p class="text-xs text-ink-muted mt-0.5">
            自由显示、隐藏或调整顺序（桌面端左侧与移动端底部同步生效，邮箱与设置固定保留，共 {{ MIN_NAV_TABS }}–{{ MAX_NAV_TABS }} 项）
          </p>
        </div>
        <AppButton size="sm" variant="ghost" @click="runNavAction(() => nav.resetNavTabs())">
          恢复默认
        </AppButton>
      </div>

      <div class="divide-y divide-[var(--border-hairline)] text-sm">
        <div
          v-for="(item, idx) in nav.visibleNavItems"
          :key="item.key"
          class="py-2 flex items-center justify-between gap-2"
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

      <div v-if="nav.hiddenNavItems.length" class="pt-2 space-y-2">
        <div class="text-xs font-medium text-ink-secondary">已隐藏模块</div>
        <div class="divide-y divide-[var(--border-hairline)] text-sm">
          <div
            v-for="item in nav.hiddenNavItems"
            :key="item.key"
            class="py-2 flex items-center justify-between gap-2"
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
    </section>

    <section class="bg-surface-1 rounded-outer hairline p-5 space-y-3">
      <div class="flex items-center justify-between">
        <h2 class="text-sm font-semibold">邮箱账号</h2>
        <AppButton size="sm" variant="primary" @click="editingAccId = null; wizardOpen = true">添加账号</AppButton>
      </div>
      <div class="divide-y divide-[var(--border-hairline)] text-sm">
        <div v-for="acc in mail.accounts" :key="acc.id" class="py-2.5 flex items-center justify-between gap-2">
          <div>
            <div class="font-medium">{{ acc.name }}</div>
            <div class="text-xs text-ink-muted">{{ acc.email }} · {{ acc.protocol.toUpperCase() }}</div>
          </div>
          <div class="flex items-center gap-2">
            <AppButton size="sm" @click="editingAccId = acc.id; wizardOpen = true">编辑</AppButton>
            <AppButton size="sm" variant="ghost" @click="deleteAccount(acc.id)">删除</AppButton>
          </div>
        </div>
      </div>
    </section>

    <section v-if="isAdmin" class="bg-surface-1 rounded-outer hairline p-5 space-y-4">
      <div class="space-y-1">
        <h2 class="text-sm font-semibold">邮箱 OAuth2 平台凭据（仅管理员）</h2>
        <p class="text-xs text-ink-muted">
          配置一次后，全站用户添加 Outlook / Live / Hotmail 与 Gmail 邮箱可直接一键授权，无需每次填写应用凭据（主密钥加密存储，不回显明文）。
        </p>
      </div>
      <div class="flex items-center justify-between gap-2 text-xs text-ink-muted bg-surface-2 p-2.5 rounded-inner hairline">
        <span class="break-all">回调地址：{{ oauthCfg.redirect_uri || mail.oauthRedirectUri }}</span>
        <button
          type="button"
          class="inline-flex items-center gap-1 text-accent hover:underline shrink-0"
          @click="copyOAuthRedirectUri"
        >
          <Copy :size="13" />
          复制
        </button>
      </div>
      <div class="space-y-2">
        <div class="flex items-center gap-2 text-xs font-medium">
          <span>Microsoft（Outlook / Live / Hotmail / Microsoft 365）</span>
          <AppBadge :tone="oauthCfg.outlook.client_id.trim() ? 'green' : 'neutral'">
            {{ oauthCfg.outlook.client_id.trim() ? '已配置' : '未配置' }}
          </AppBadge>
        </div>
        <div class="grid grid-cols-1 sm:grid-cols-2 gap-2">
          <AppInput v-model="oauthCfg.outlook.client_id" placeholder="Microsoft 应用程序（客户端）ID" />
          <AppInput
            v-model="oauthCfg.outlook.client_secret"
            type="password"
            :placeholder="oauthCfg.outlook.has_client_secret ? '密钥已加密保存（留空保留）' : 'Microsoft 客户端密码值（Value）'"
          />
        </div>
      </div>
      <div class="space-y-2">
        <div class="flex items-center gap-2 text-xs font-medium">
          <span>Google（Gmail / Google Workspace）</span>
          <AppBadge :tone="oauthCfg.gmail.client_id.trim() ? 'green' : 'neutral'">
            {{ oauthCfg.gmail.client_id.trim() ? '已配置' : '未配置' }}
          </AppBadge>
        </div>
        <div class="grid grid-cols-1 sm:grid-cols-2 gap-2">
          <AppInput v-model="oauthCfg.gmail.client_id" placeholder="Google OAuth2 Client ID" />
          <AppInput
            v-model="oauthCfg.gmail.client_secret"
            type="password"
            :placeholder="oauthCfg.gmail.has_client_secret ? '密钥已加密保存（留空保留）' : 'Google Client Secret'"
          />
        </div>
      </div>
      <AppButton size="sm" variant="primary" @click="saveOAuthCfg">保存 OAuth2 凭据</AppButton>
    </section>

    <section v-if="isAdmin" class="bg-surface-1 rounded-outer hairline p-5 space-y-3">
      <h2 class="text-sm font-semibold">自动收信频率（仅管理员）</h2>
      <div class="flex items-center gap-2 text-sm">
        <AppInput v-model="syncInterval" type="number" class="w-28" />
        <span class="text-xs text-ink-muted">分钟（0 表示关闭轮询）</span>
        <AppButton size="sm" variant="primary" @click="saveSync">保存</AppButton>
      </div>
    </section>

    <section class="bg-surface-1 rounded-outer hairline p-5 space-y-3">
      <h2 class="text-sm font-semibold">邮件标签</h2>
      <div class="flex flex-wrap gap-2 items-center">
        <AppInput v-model="newTag.name" placeholder="标签名" class="w-48" />
        <input v-model="newTag.color" type="color" class="w-9 h-9 rounded-inner hairline cursor-pointer" />
        <AppButton size="sm" variant="primary" @click="addTag">新增标签</AppButton>
      </div>
      <div class="flex flex-wrap gap-2">
        <span
          v-for="t in tags"
          :key="t.id"
          class="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full text-xs text-white"
          :style="{ backgroundColor: t.color }"
        >
          {{ t.name }}
          <button class="opacity-80 hover:opacity-100" @click="removeTag(t.id)">×</button>
        </span>
      </div>
    </section>

    <section class="bg-surface-1 rounded-outer hairline p-5 space-y-3">
      <h2 class="text-sm font-semibold">邮件签名</h2>
      <div class="grid grid-cols-1 sm:grid-cols-3 gap-2">
        <AppInput v-model="newSig.name" placeholder="签名名称" />
        <AppInput v-model="newSig.html_body" placeholder="签名内容（支持 HTML）" class="sm:col-span-2" />
      </div>
      <AppButton size="sm" variant="primary" @click="addSignature">保存签名</AppButton>
      <div class="divide-y divide-[var(--border-hairline)] text-xs">
        <div v-for="s in signatures" :key="s.id" class="py-2 flex items-center justify-between gap-2">
          <div>
            <span class="font-medium">{{ s.name }}</span>
            <AppBadge v-if="s.is_default" class="ml-2" tone="blue">默认</AppBadge>
          </div>
          <div class="flex gap-2">
            <AppButton v-if="!s.is_default" size="sm" variant="ghost" @click="setDefaultSig(s.id)">设为默认</AppButton>
            <AppButton size="sm" variant="ghost" @click="removeSignature(s.id)">删除</AppButton>
          </div>
        </div>
      </div>
    </section>

    <section class="bg-surface-1 rounded-outer hairline p-5 space-y-3">
      <h2 class="text-sm font-semibold">邮件模板</h2>
      <div class="grid grid-cols-1 sm:grid-cols-2 gap-2">
        <AppInput v-model="newTpl.name" placeholder="模板名称" />
        <AppInput v-model="newTpl.subject" placeholder="默认主题" />
      </div>
      <textarea
        v-model="newTpl.html_body"
        rows="3"
        placeholder="模板正文内容"
        class="w-full p-2.5 rounded-inner text-xs bg-surface-1 hairline input-focus"
      />
      <AppButton size="sm" variant="primary" @click="addTemplate">保存模板</AppButton>
      <div class="divide-y divide-[var(--border-hairline)] text-xs">
        <div v-for="tpl in templates" :key="tpl.id" class="py-2 flex items-center justify-between gap-2">
          <div class="min-w-0">
            <span class="font-medium">{{ tpl.name }}</span>
            <span class="text-ink-muted ml-2">{{ tpl.subject }}</span>
          </div>
          <AppButton size="sm" variant="ghost" @click="removeTemplate(tpl.id)">删除</AppButton>
        </div>
      </div>
    </section>

    <section class="bg-surface-1 rounded-outer hairline p-5 space-y-3">
      <div class="flex items-center justify-between">
        <h2 class="text-sm font-semibold">自动收信规则</h2>
        <AppButton size="sm" @click="runRulesNow">立即对收件箱执行</AppButton>
      </div>
      <div class="grid grid-cols-1 sm:grid-cols-5 gap-2">
        <AppInput v-model="newRule.name" placeholder="规则名称" />
        <select v-model="newRule.field" class="h-9 px-2 rounded-inner text-xs bg-surface-1 hairline">
          <option value="subject">主题</option>
          <option value="from">发件人</option>
          <option value="to">收件人</option>
          <option value="body">正文</option>
        </select>
        <select v-model="newRule.op" class="h-9 px-2 rounded-inner text-xs bg-surface-1 hairline">
          <option value="contains">包含</option>
          <option value="not_contains">不包含</option>
          <option value="equals">等于</option>
          <option value="starts_with">开头是</option>
          <option value="ends_with">结尾是</option>
        </select>
        <AppInput v-model="newRule.value" placeholder="匹配关键字" />
        <select v-model="newRule.action" class="h-9 px-2 rounded-inner text-xs bg-surface-1 hairline">
          <option value="mark_read">标为已读</option>
          <option value="mark_flagged">加旗标</option>
          <option value="move_to_trash">移入废纸篓</option>
          <option value="add_tag">加标签</option>
          <option value="move_to_folder">移动到文件夹</option>
        </select>
      </div>
      <div v-if="newRule.action === 'add_tag' || newRule.action === 'move_to_folder'" class="flex gap-2">
        <select v-if="newRule.action === 'add_tag'" v-model="newRule.target_id" class="h-9 px-2 rounded-inner text-xs bg-surface-1 hairline">
          <option v-for="t in tags" :key="t.id" :value="t.id">{{ t.name }}</option>
        </select>
        <select v-else v-model="newRule.target_id" class="h-9 px-2 rounded-inner text-xs bg-surface-1 hairline">
          <option v-for="f in mail.allFoldersFlat()" :key="f.id" :value="f.id">{{ f.name }}</option>
        </select>
      </div>
      <AppButton size="sm" variant="primary" @click="addRule">添加规则</AppButton>
      <div class="divide-y divide-[var(--border-hairline)] text-xs">
        <div v-for="r in rules" :key="r.id" class="py-2 flex items-center justify-between gap-2">
          <div>
            <span class="font-medium">{{ r.name }}</span>
            <AppBadge class="ml-2" :tone="r.enabled ? 'green' : 'neutral'">{{ r.enabled ? '已启用' : '已停用' }}</AppBadge>
          </div>
          <div class="flex gap-2">
            <AppButton size="sm" variant="ghost" @click="toggleRule(r)">{{ r.enabled ? '停用' : '启用' }}</AppButton>
            <AppButton size="sm" variant="ghost" @click="removeRule(r.id)">删除</AppButton>
          </div>
        </div>
      </div>
    </section>

    <section v-if="isAdmin" class="bg-surface-1 rounded-outer hairline p-5 space-y-3">
      <h2 class="text-sm font-semibold">邮件追踪配置（仅管理员）</h2>
      <label class="inline-flex items-center gap-2 text-xs">
        <input v-model="trackerCfg.enabled" type="checkbox" class="rounded" />
        <span>启用邮件打开 / 点击追踪</span>
      </label>
      <div class="grid grid-cols-1 sm:grid-cols-2 gap-2">
        <AppInput v-model="trackerCfg.base_url" placeholder="公网追踪 Base URL（如 https://mail.example.com）" />
        <AppInput v-model="trackerCfg.self_open_grace_secs" type="number" placeholder="自开忽略窗口（秒）" />
        <AppInput
          v-model="trackerCfg.signing_secret"
          type="password"
          :placeholder="trackerCfg.has_signing_secret ? 'HMAC 密钥已配置（留空保留）' : '留空保留现有密钥'"
        />
        <AppInput
          v-model="trackerCfg.api_token"
          type="password"
          :placeholder="trackerCfg.has_api_token ? '外部 Tracker Token 已配置（留空保留）' : '外部独立 Tracker Token（内置可留空）'"
        />
      </div>
      <AppButton size="sm" variant="primary" @click="saveTrackerCfg">保存追踪配置</AppButton>
    </section>

    <section v-if="isAdmin" class="bg-surface-1 rounded-outer hairline p-5 space-y-3">
      <h2 class="text-sm font-semibold">AI / LLM 配置（仅管理员）</h2>
      <div class="text-xs text-ink-muted">
        同进程 MCP HTTP 端点：{{ aiCfg.mcp_enabled ? '已在 config.yaml 启用 (/mcp)' : '未启用（可在 config.yaml 中开启 mcp.enabled）' }}
      </div>
      <div class="grid grid-cols-1 sm:grid-cols-3 gap-2">
        <AppInput v-model="aiCfg.llm_base_url" placeholder="OpenAI 兼容 API Base URL" />
        <AppInput v-model="aiCfg.llm_model" placeholder="模型名（如 gpt-4o-mini）" />
        <AppInput
          v-model="aiCfg.llm_api_key"
          type="password"
          :placeholder="aiCfg.has_llm_api_key ? 'API Key 已配置（留空保留）' : '留空则使用本地离线助手'"
        />
      </div>
      <AppButton size="sm" variant="primary" @click="saveAiCfg">保存 AI 配置</AppButton>
    </section>

    <section v-if="isAdmin" class="bg-surface-1 rounded-outer hairline p-5 space-y-3">
      <h2 class="text-sm font-semibold">团队成员管理（仅管理员）</h2>
      <div class="divide-y divide-[var(--border-hairline)] text-xs">
        <div v-for="u in users" :key="u.id" class="py-2 flex items-center justify-between gap-2">
          <div>
            <span class="font-medium">{{ u.display_name }}</span> ({{ u.username }})
            <span v-if="u.email" class="text-ink-muted ml-1">{{ u.email }}</span>
            <AppBadge class="ml-2" :tone="u.role === 'admin' ? 'blue' : 'neutral'">{{ u.role }}</AppBadge>
            <AppBadge v-if="u.disabled" class="ml-1" tone="red">已禁用</AppBadge>
          </div>
          <div v-if="u.id !== auth.user?.id" class="flex items-center gap-2">
            <AppButton size="sm" variant="ghost" @click="toggleUserRole(u)">
              {{ u.role === 'admin' ? '降为成员' : '设为管理员' }}
            </AppButton>
            <AppButton size="sm" variant="ghost" @click="toggleUserDisabled(u)">
              {{ u.disabled ? '启用' : '禁用' }}
            </AppButton>
          </div>
        </div>
      </div>
    </section>

    <section v-if="isAdmin" class="bg-surface-1 rounded-outer hairline p-5 space-y-3">
      <h2 class="text-sm font-semibold">数据备份与还原（仅管理员）</h2>
      <p class="text-xs text-ink-muted">导出完整 SQLite 快照与去重附件为 ZIP；还原前执行 SHA-256 与路径安全校验。</p>
      <div class="flex flex-wrap gap-2">
        <a
          href="/api/backup/export"
          class="h-9 px-3.5 rounded-inner text-sm bg-accent text-white hover:bg-accent-hover inline-flex items-center"
        >
          下载完整备份 ZIP
        </a>
        <label class="h-9 px-3.5 rounded-inner text-sm bg-surface-2 hairline hover:bg-surface-3 inline-flex items-center cursor-pointer">
          上传备份 ZIP 还原
          <input type="file" accept=".zip" class="hidden" @change="restoreBackup" />
        </label>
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
