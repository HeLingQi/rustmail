import { defineStore } from 'pinia'
import { ref } from 'vue'
import { api } from '@/api/client'
import { useAuthStore } from '@/stores/auth'
import { useNavStore } from '@/stores/nav'
import type {
  Account,
  Folder,
  MailTemplate,
  MessageDetailResponse,
  MessageSummary,
  ProviderPreset,
  PublicUser,
  SavedSearch,
  SharedOAuthAvailability,
  Signature,
  Tag,
} from '@/types'

interface ListCacheEntry {
  items: MessageSummary[]
  total: number
  threadCounts: Record<string, number>
}

interface BootstrapPayload {
  authenticated: boolean
  user: PublicUser | null
  csrf_token: string | null
  mobile_tabs?: string[] | null
  accounts?: Account[]
  folders_by_account?: Record<string, Folder[]>
  tags?: Tag[]
  saved_searches?: SavedSearch[]
  today_unread_count?: number
  unreplied_3d_count?: number
  signatures?: Signature[]
  templates?: MailTemplate[]
  presets?: ProviderPreset[]
  oauth_redirect_uri?: string
  shared_oauth?: SharedOAuthAvailability
  initial_scope?: ListScope
  messages?: MessageSummary[]
  total?: number
  thread_counts?: Record<string, number>
}

const MAX_DETAIL_CACHE = 40
const MAX_LIST_CACHE = 16
// Keep cached detail entries shorter than the backend's 30m minimum image-proxy token TTL.
const DETAIL_CACHE_TTL_MS = 25 * 60 * 1000

export type ListScope =
  | { type: 'folder'; id: string; title: string }
  | { type: 'saved'; id: string; title: string }
  | { type: 'tag'; id: string; title: string }
  | { type: 'flagged'; title: string }

export const useMailStore = defineStore('mail', () => {
  const accounts = ref<Account[]>([])
  const foldersByAccount = ref<Record<string, Folder[]>>({})
  const tags = ref<Tag[]>([])
  const savedSearches = ref<SavedSearch[]>([])
  const todayUnreadCount = ref(0)
  const unreplied3dCount = ref(0)
  const signatures = ref<Signature[]>([])
  const templates = ref<MailTemplate[]>([])
  const presets = ref<ProviderPreset[]>([])
  const oauthRedirectUri = ref('')
  const sharedOAuth = ref<SharedOAuthAvailability>({ outlook: false, gmail: false })

  const activeScope = ref<ListScope>({ type: 'saved', id: 'today_unread', title: '今天未读' })
  const filter = ref<'all' | 'unread' | 'flagged'>('all')
  const sort = ref<'date_desc' | 'date_asc' | 'size_desc'>('date_desc')
  const threaded = ref(false)
  const searchQuery = ref('')
  const page = ref(1)
  const pageSize = ref(50)
  const total = ref(0)
  const messages = ref<MessageSummary[]>([])
  const threadCounts = ref<Record<string, number>>({})
  const selectedIds = ref<Set<string>>(new Set())

  const selectedMessageId = ref<string | null>(null)
  const detail = ref<MessageDetailResponse | null>(null)
  const loadingList = ref(false)
  const loadingDetail = ref(false)
  let openSeq = 0
  let listSeq = 0
  let prefetchRunning = false
  const detailCache = new Map<string, { data: MessageDetailResponse; fetchedAt: number }>()
  const listCache = new Map<string, ListCacheEntry>()
  const bootstrapped = ref(false)
  const syncing = ref(false)
  const syncStatus = ref('')
  const lastOAuthResult = ref<{
    ok: boolean
    result_id: string | null
    provider: string
    message: string
    authorized_email?: string | null
  } | null>(null)

  function detailCacheKey(id: string, allowRemoteImages: boolean, dark: boolean): string {
    return `${id}:${allowRemoteImages ? 1 : 0}:${dark ? 1 : 0}`
  }

  function putDetailCache(key: string, val: MessageDetailResponse) {
    if (detailCache.has(key)) detailCache.delete(key)
    detailCache.set(key, { data: val, fetchedAt: Date.now() })
    if (detailCache.size > MAX_DETAIL_CACHE) {
      const oldest = detailCache.keys().next().value
      if (oldest !== undefined) detailCache.delete(oldest)
    }
  }

  function hasFreshDetailCache(key: string): boolean {
    const hit = detailCache.get(key)
    if (!hit) return false
    if (Date.now() - hit.fetchedAt > DETAIL_CACHE_TTL_MS) {
      detailCache.delete(key)
      return false
    }
    return true
  }

  function getDetailCache(key: string): MessageDetailResponse | undefined {
    const hit = detailCache.get(key)
    if (!hit) return undefined
    if (Date.now() - hit.fetchedAt > DETAIL_CACHE_TTL_MS) {
      detailCache.delete(key)
      return undefined
    }
    detailCache.delete(key)
    detailCache.set(key, hit)
    return hit.data
  }

  function evictMessageCache(id: string) {
    const prefix = `${id}:`
    for (const key of detailCache.keys()) {
      if (key.startsWith(prefix)) detailCache.delete(key)
    }
  }

  function updateCachedRead(id: string, isRead: boolean) {
    const prefix = `${id}:`
    for (const [key, entry] of detailCache.entries()) {
      if (key.startsWith(prefix)) entry.data.detail.summary.is_read = isRead
    }
  }

  function updateCachedFlag(id: string, isFlagged: boolean) {
    const prefix = `${id}:`
    for (const [key, entry] of detailCache.entries()) {
      if (key.startsWith(prefix)) entry.data.detail.summary.is_flagged = isFlagged
    }
  }

  function clearCaches() {
    detailCache.clear()
    listCache.clear()
  }

  function resetUserState() {
    openSeq++
    listSeq++
    clearCaches()
    accounts.value = []
    foldersByAccount.value = {}
    tags.value = []
    savedSearches.value = []
    todayUnreadCount.value = 0
    unreplied3dCount.value = 0
    signatures.value = []
    templates.value = []
    messages.value = []
    threadCounts.value = {}
    total.value = 0
    selectedIds.value = new Set()
    selectedMessageId.value = null
    detail.value = null
    bootstrapped.value = false
    syncing.value = false
    syncStatus.value = ''
    lastOAuthResult.value = null
  }

  function currentListCacheKey(): string {
    const s = activeScope.value
    const scopePart = s.type === 'flagged' ? 'flagged' : `${s.type}:${s.id}`
    return `${scopePart}|${filter.value}|${sort.value}|${threaded.value ? 1 : 0}|${page.value}|${searchQuery.value.trim()}`
  }

  function putListCache(key: string, entry: ListCacheEntry) {
    if (listCache.has(key)) listCache.delete(key)
    listCache.set(key, entry)
    if (listCache.size > MAX_LIST_CACHE) {
      const oldest = listCache.keys().next().value
      if (oldest !== undefined) listCache.delete(oldest)
    }
  }

  function invalidateListCache() {
    listCache.clear()
  }

  async function bootstrapSession() {
    const auth = useAuthStore()
    const nav = useNavStore()
    try {
      const res = await api.get<BootstrapPayload>('/api/bootstrap')
      auth.applySession({
        authenticated: res.authenticated,
        user: res.user,
        csrf_token: res.csrf_token,
      })
      if (!res.authenticated) {
        resetUserState()
        return
      }
      nav.applyFromServer(res.mobile_tabs)
      accounts.value = res.accounts || []
      foldersByAccount.value = res.folders_by_account || {}
      tags.value = res.tags || []
      savedSearches.value = res.saved_searches || []
      todayUnreadCount.value = res.today_unread_count || 0
      unreplied3dCount.value = res.unreplied_3d_count || 0
      signatures.value = res.signatures || []
      templates.value = res.templates || []
      presets.value = res.presets || []
      oauthRedirectUri.value = res.oauth_redirect_uri || ''
      sharedOAuth.value = res.shared_oauth || { outlook: false, gmail: false }
      if (res.initial_scope) activeScope.value = res.initial_scope
      messages.value = res.messages || []
      total.value = res.total || 0
      threadCounts.value = res.thread_counts || {}
      selectedIds.value = new Set()
      putListCache(currentListCacheKey(), {
        items: [...messages.value],
        total: total.value,
        threadCounts: { ...threadCounts.value },
      })
      bootstrapped.value = true
    } catch {
      auth.initialized = true
    }
  }

  async function loadBootstrap() {
    try {
      const [accRes, tagRes, ssRes, sigRes, tplRes, presetRes] = await Promise.all([
        api.get<{ accounts: Account[] }>('/api/accounts'),
        api.get<{ tags: Tag[] }>('/api/tags'),
        api.get<{
          items: SavedSearch[]
          today_unread_count: number
          unreplied_3d_count: number
        }>('/api/saved-searches'),
        api.get<{ items: Signature[] }>('/api/signatures'),
        api.get<{ items: MailTemplate[] }>('/api/templates'),
        api.get<{
          presets: ProviderPreset[]
          oauth_redirect_uri: string
          shared_oauth?: SharedOAuthAvailability
        }>('/api/presets'),
      ])
      accounts.value = accRes.accounts
      tags.value = tagRes.tags
      savedSearches.value = ssRes.items
      todayUnreadCount.value = ssRes.today_unread_count
      unreplied3dCount.value = ssRes.unreplied_3d_count
      signatures.value = sigRes.items
      templates.value = tplRes.items
      presets.value = presetRes.presets
      oauthRedirectUri.value = presetRes.oauth_redirect_uri
      sharedOAuth.value = presetRes.shared_oauth || { outlook: false, gmail: false }

      await Promise.all(accounts.value.map((a) => loadFolders(a.id)))

      if (accounts.value.length > 0 && activeScope.value.type === 'saved') {
        const firstFolders = foldersByAccount.value[accounts.value[0].id] || []
        const inbox = firstFolders.find((f) => f.role === 'inbox')
        if (inbox) {
          activeScope.value = { type: 'folder', id: inbox.id, title: inbox.name }
        }
      }
      await loadMessages()
    } finally {
      bootstrapped.value = true
    }
  }

  async function loadPresets() {
    const res = await api.get<{
      presets: ProviderPreset[]
      oauth_redirect_uri: string
      shared_oauth?: SharedOAuthAvailability
    }>('/api/presets')
    presets.value = res.presets
    oauthRedirectUri.value = res.oauth_redirect_uri
    sharedOAuth.value = res.shared_oauth || { outlook: false, gmail: false }
  }

  async function loadAccounts() {
    const res = await api.get<{ accounts: Account[] }>('/api/accounts')
    accounts.value = res.accounts
    await Promise.all(accounts.value.map((a) => loadFolders(a.id)))
  }

  async function loadFolders(accountId: string) {
    const res = await api.get<{ folders: Folder[] }>(`/api/accounts/${accountId}/folders`)
    foldersByAccount.value = { ...foldersByAccount.value, [accountId]: res.folders }
  }

  async function loadTags() {
    const res = await api.get<{ tags: Tag[] }>('/api/tags')
    tags.value = res.tags
  }

  async function loadSavedSearches() {
    const res = await api.get<{
      items: SavedSearch[]
      today_unread_count: number
      unreplied_3d_count: number
    }>('/api/saved-searches')
    savedSearches.value = res.items
    todayUnreadCount.value = res.today_unread_count
    unreplied3dCount.value = res.unreplied_3d_count
  }

  async function loadMessages() {
    const seq = ++listSeq
    const cacheKey = currentListCacheKey()
    const cached = listCache.get(cacheKey)
    if (cached) {
      messages.value = [...cached.items]
      total.value = cached.total
      threadCounts.value = { ...cached.threadCounts }
      loadingList.value = false
    } else {
      loadingList.value = true
    }
    try {
      const params = new URLSearchParams()
      params.set('page', String(page.value))
      params.set('page_size', String(pageSize.value))
      params.set('filter', filter.value)
      params.set('sort', sort.value)
      params.set('threaded', String(threaded.value))
      if (searchQuery.value.trim()) {
        params.set('q', searchQuery.value.trim())
        if (activeScope.value.type === 'folder') {
          params.set('folder_id', activeScope.value.id)
        }
      } else if (activeScope.value.type === 'folder') {
        params.set('folder_id', activeScope.value.id)
      } else if (activeScope.value.type === 'saved') {
        params.set('saved_search_id', activeScope.value.id)
      } else if (activeScope.value.type === 'tag') {
        params.set('tag_id', activeScope.value.id)
      } else if (activeScope.value.type === 'flagged') {
        params.set('flagged', 'true')
      }
      const res = await api.get<{
        items: MessageSummary[]
        total: number
        thread_counts: Record<string, number>
      }>(`/api/messages?${params.toString()}`)
      if (seq !== listSeq) return
      messages.value = res.items
      total.value = res.total
      threadCounts.value = res.thread_counts || {}
      selectedIds.value = new Set()
      putListCache(cacheKey, {
        items: [...res.items],
        total: res.total,
        threadCounts: { ...(res.thread_counts || {}) },
      })
    } finally {
      if (seq === listSeq) loadingList.value = false
    }
  }

  function adjustUnreadCount(accountId: string, folderId: string, delta: number, sentAt?: number) {
    const folders = foldersByAccount.value[accountId]
    if (folders) {
      const target = folders.find((f) => f.id === folderId)
      if (target) {
        target.unread_count = Math.max(0, (target.unread_count || 0) + delta)
        foldersByAccount.value = { ...foldersByAccount.value, [accountId]: [...folders] }
      }
    }
    if (sentAt !== undefined) {
      const startOfToday = new Date()
      startOfToday.setHours(0, 0, 0, 0)
      if (sentAt * 1000 >= startOfToday.getTime()) {
        todayUnreadCount.value = Math.max(0, todayUnreadCount.value + delta)
      }
    }
    if (
      filter.value === 'unread' ||
      (activeScope.value.type === 'saved' && activeScope.value.id === 'today_unread')
    ) {
      total.value = Math.max(0, total.value + delta)
    }
  }

  async function openMessage(id: string, allowRemoteImages = true, dark = false) {
    const seq = ++openSeq
    selectedMessageId.value = id
    const key = detailCacheKey(id, allowRemoteImages, dark)
    const cached = getDetailCache(key)
    if (cached) {
      detail.value = cached
      loadingDetail.value = false
    } else {
      loadingDetail.value = true
    }

    const row = messages.value.find((m) => m.id === id)
    let markedOptimistically = false
    if (row && !row.is_read) {
      markedOptimistically = true
      row.is_read = true
      updateCachedRead(id, true)
      adjustUnreadCount(row.account_id, row.folder_id, -1, row.sent_at)
      api.patch(`/api/messages/${encodeURIComponent(id)}/read`, { is_read: true }).catch(() => {
        row.is_read = false
        updateCachedRead(id, false)
        adjustUnreadCount(row.account_id, row.folder_id, 1, row.sent_at)
        loadFolders(row.account_id).catch(() => {})
        loadSavedSearches().catch(() => {})
      })
    }

    if (cached) return

    try {
      const res = await api.get<MessageDetailResponse>(
        `/api/messages/${encodeURIComponent(id)}?allow_remote_images=${allowRemoteImages}&dark=${dark}`,
      )
      if (seq !== openSeq) return
      if (!res.detail.summary.is_read) {
        res.detail.summary.is_read = true
        if (!markedOptimistically) {
          const s = res.detail.summary
          adjustUnreadCount(s.account_id, s.folder_id, -1, s.sent_at)
          api.patch(`/api/messages/${encodeURIComponent(id)}/read`, { is_read: true }).catch(() => {
            updateCachedRead(id, false)
            adjustUnreadCount(s.account_id, s.folder_id, 1, s.sent_at)
            loadFolders(s.account_id).catch(() => {})
            loadSavedSearches().catch(() => {})
          })
        }
      }
      putDetailCache(key, res)
      detail.value = res
    } finally {
      if (seq === openSeq) loadingDetail.value = false
    }
  }

  function prefetchTopMessages(dark = false) {
    if (prefetchRunning || messages.value.length === 0) return
    const auth = useAuthStore()
    if (!auth.authenticated) return
    const unread = messages.value.filter((m) => !m.is_read)
    const rest = messages.value.filter((m) => m.is_read)
    const candidates = [...unread, ...rest]
      .filter((m) => !hasFreshDetailCache(detailCacheKey(m.id, true, dark)))
      .slice(0, 3)
      .map((m) => m.id)
    if (candidates.length === 0) return

    const schedule =
      typeof window !== 'undefined' && 'requestIdleCallback' in window
        ? (fn: () => void) =>
            (window as Window & { requestIdleCallback: (cb: () => void, o?: { timeout: number }) => number }).requestIdleCallback(
              fn,
              { timeout: 1500 },
            )
        : (fn: () => void) => window.setTimeout(fn, 300)

    prefetchRunning = true
    const runSeq = listSeq
    schedule(async () => {
      try {
        for (const id of candidates) {
          if (!auth.authenticated || loadingDetail.value || runSeq !== listSeq) break
          const key = detailCacheKey(id, true, dark)
          if (hasFreshDetailCache(key)) continue
          const res = await api
            .get<MessageDetailResponse>(
              `/api/messages/${encodeURIComponent(id)}?allow_remote_images=true&dark=${dark}`,
            )
            .catch(() => null)
          if (res && auth.authenticated && runSeq === listSeq) putDetailCache(key, res)
        }
      } finally {
        prefetchRunning = false
      }
    })
  }

  async function refreshSideCounts() {
    await Promise.all([loadAccounts(), loadSavedSearches()])
  }

  async function setReadState(id: string, isRead: boolean) {
    const row = messages.value.find((m) => m.id === id)
    const targetSummary =
      row || (detail.value?.detail.summary.id === id ? detail.value.detail.summary : null)
    const prevRead = targetSummary ? targetSummary.is_read : !isRead
    const changed = prevRead !== isRead

    if (row) row.is_read = isRead
    if (detail.value?.detail.summary.id === id) {
      detail.value.detail.summary.is_read = isRead
    }
    updateCachedRead(id, isRead)
    if (changed && targetSummary) {
      adjustUnreadCount(
        targetSummary.account_id,
        targetSummary.folder_id,
        isRead ? -1 : 1,
        targetSummary.sent_at,
      )
    }

    try {
      await api.patch(`/api/messages/${encodeURIComponent(id)}/read`, { is_read: isRead })
    } catch (err) {
      if (row) row.is_read = prevRead
      if (detail.value?.detail.summary.id === id) {
        detail.value.detail.summary.is_read = prevRead
      }
      updateCachedRead(id, prevRead)
      if (changed && targetSummary) {
        adjustUnreadCount(
          targetSummary.account_id,
          targetSummary.folder_id,
          isRead ? 1 : -1,
          targetSummary.sent_at,
        )
      }
      if (targetSummary) {
        loadFolders(targetSummary.account_id).catch(() => {})
      }
      loadSavedSearches().catch(() => {})
      throw err
    }
  }

  function setScope(scope: ListScope) {
    activeScope.value = scope
    page.value = 1
    searchQuery.value = ''
    loadMessages()
  }

  const allFoldersFlat = () =>
    Object.values(foldersByAccount.value).flat()

  return {
    accounts,
    foldersByAccount,
    tags,
    savedSearches,
    todayUnreadCount,
    unreplied3dCount,
    signatures,
    templates,
    presets,
    oauthRedirectUri,
    sharedOAuth,
    activeScope,
    filter,
    sort,
    threaded,
    searchQuery,
    page,
    pageSize,
    total,
    messages,
    threadCounts,
    selectedIds,
    selectedMessageId,
    detail,
    loadingList,
    loadingDetail,
    bootstrapped,
    syncing,
    syncStatus,
    lastOAuthResult,
    bootstrapSession,
    loadBootstrap,
    loadPresets,
    loadAccounts,
    loadFolders,
    loadTags,
    loadSavedSearches,
    loadMessages,
    openMessage,
    prefetchTopMessages,
    evictMessageCache,
    updateCachedFlag,
    invalidateListCache,
    clearCaches,
    resetUserState,
    setReadState,
    refreshSideCounts,
    setScope,
    allFoldersFlat,
  }
})
