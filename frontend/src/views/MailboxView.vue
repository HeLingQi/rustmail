<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import {
  ArrowDown,
  Check,
  ChevronLeft,
  ChevronRight,
  Clock,
  Flag,
  FolderPlus,
  Loader2,
  Mail as MailIcon,
  MailOpen,
  Paperclip,
  PenSquare,
  Plus,
  RefreshCw,
  Reply,
  Search,
  Sparkles,
  Tag as TagIcon,
  Trash2,
  X,
} from 'lucide-vue-next'
import AppButton from '@/components/atoms/AppButton.vue'
import AppBadge from '@/components/atoms/AppBadge.vue'
import AppEmptyState from '@/components/atoms/AppEmptyState.vue'
import AccountWizardModal from '@/components/molecules/AccountWizardModal.vue'
import ComposeModal from '@/components/molecules/ComposeModal.vue'
import { api } from '@/api/client'
import { useMailStore } from '@/stores/mail'
import { useThemeStore } from '@/stores/theme'
import { useToastStore } from '@/stores/toast'
import { useImeEnter } from '@/composables/useImeEnter'
import { useHorizontalSwipe } from '@/composables/useHorizontalSwipe'
import { useMobileBackHistory } from '@/composables/useMobileBackHistory'
import { formatDateTime, formatTimeShort, middleTruncate, trackStatusLabel } from '@/utils/format'
import { renderMarkdown } from '@/utils/markdown'
import type { Account } from '@/types'

const mail = useMailStore()
const theme = useThemeStore()
const toast = useToastStore()
const { onCompositionEnd, isSafeEnter } = useImeEnter()

const wizardOpen = ref(false)
const composeOpen = ref(false)
const composeInit = ref({ to: '', subject: '', body: '', inReplyTo: null as string | null })
const allowRemoteImages = ref(true)
const readerTab = ref<'body' | 'plain' | 'corr' | 'track'>('body')
const aiSummary = ref<{ modelLabel: string; content: string } | null>(null)
const aiLoading = ref(false)

const mobilePane = ref<'folders' | 'list' | 'reader'>('list')
const paneHistory = useMobileBackHistory(() => {
  mobilePane.value = 'list'
})

function setMobilePane(pane: 'folders' | 'list' | 'reader') {
  if (pane === mobilePane.value) return
  if (pane === 'list') {
    mobilePane.value = 'list'
    paneHistory.pop()
  } else {
    if (mobilePane.value === 'list') paneHistory.push()
    mobilePane.value = pane
  }
}

// Persistent mailbox collapse state in sidebar (stored in localStorage).
const COLLAPSED_ACCOUNTS_KEY = 'rustmail:collapsedAccounts'
function loadCollapsedAccounts(): Set<string> {
  try {
    const raw = localStorage.getItem(COLLAPSED_ACCOUNTS_KEY)
    const parsed = raw ? JSON.parse(raw) : []
    return new Set(Array.isArray(parsed) ? parsed.filter((v): v is string => typeof v === 'string') : [])
  } catch {
    return new Set()
  }
}
const collapsedAccountIds = ref<Set<string>>(loadCollapsedAccounts())

function isAccountCollapsed(accId: string): boolean {
  return collapsedAccountIds.value.has(accId)
}

function toggleAccountCollapse(accId: string) {
  const next = new Set(collapsedAccountIds.value)
  if (next.has(accId)) next.delete(accId)
  else next.add(accId)
  collapsedAccountIds.value = next
  try {
    localStorage.setItem(COLLAPSED_ACCOUNTS_KEY, JSON.stringify(Array.from(next)))
  } catch {
    // Ignore storage quota / privacy mode errors.
  }
}

function isAccountActive(accId: string): boolean {
  if (mail.activeScope.type !== 'folder') return false
  const folderId = mail.activeScope.id
  return (mail.foldersByAccount[accId] || []).some((f) => f.id === folderId)
}

function accountUnreadBadge(acc: Account): number {
  const inbox = (mail.foldersByAccount[acc.id] || []).find((f) => f.role === 'inbox')
  return inbox ? inbox.unread_count : acc.unread_count
}

function openAccountInbox(accId: string) {
  const folders = mail.foldersByAccount[accId] || []
  const target = folders.find((f) => f.role === 'inbox') || folders[0]
  if (!target) return
  mail.setScope({ type: 'folder', id: target.id, title: target.name })
  setMobilePane('list')
}

// Mobile horizontal swipe gestures (pane pull/push + mail row quick actions).
const PANE_SWIPE_THRESHOLD = 76
const PANE_FLICK_VX = 0.45
const PANE_FLICK_MIN_DX = 30
const ROW_ACTION_WIDTH = 180

const isMobileViewport = () => window.innerWidth < 768
const activePaneDrag = ref<'none' | 'close-reader' | 'close-folders' | 'open-folders'>('none')
const readerDragX = ref(0)
const foldersDragX = ref(0)
const openFoldersDragX = ref(0)

const swipedRowId = ref<string | null>(null)
const draggingRowId = ref<string | null>(null)
const closingRowId = ref<string | null>(null)
const rowDragOffset = ref(0)
let rowCloseTimer: ReturnType<typeof setTimeout> | null = null
let activeTouchRowId: string | null = null
let listSwipeMode: 'none' | 'open-folders' | 'swipe-row' | 'close-row' = 'none'
let listSwipeStartOffset = 0
let suppressClickUntil = 0

function closeSwipedRow() {
  if (!swipedRowId.value) return
  if (rowCloseTimer) clearTimeout(rowCloseTimer)
  closingRowId.value = swipedRowId.value
  swipedRowId.value = null
  rowCloseTimer = setTimeout(() => {
    closingRowId.value = null
    rowCloseTimer = null
  }, 280)
}

function rowOffset(id: string): number {
  if (draggingRowId.value === id) return rowDragOffset.value
  if (swipedRowId.value === id) return -ROW_ACTION_WIDTH
  return 0
}

function rowSlideStyle(id: string) {
  const x = rowOffset(id)
  return x !== 0 ? { transform: `translate3d(${x}px, 0, 0)` } : undefined
}

const pane1Style = computed(() => {
  if (activePaneDrag.value === 'close-folders') {
    return { transform: `translate3d(${foldersDragX.value}px, 0, 0)` }
  }
  if (activePaneDrag.value === 'open-folders') {
    return { transform: `translate3d(calc(-100% + ${openFoldersDragX.value}px), 0, 0)` }
  }
  return undefined
})

const pane2Style = computed(() => {
  const vw = Math.max(1, window.innerWidth)
  if (activePaneDrag.value === 'close-reader') {
    const progress = Math.min(1, readerDragX.value / vw)
    return { transform: `translate3d(${Math.round(-32 * (1 - progress))}px, 0, 0)` }
  }
  if (activePaneDrag.value === 'close-folders') {
    const progress = Math.min(1, Math.abs(foldersDragX.value) / vw)
    return { transform: `translate3d(${Math.round(32 * (1 - progress))}px, 0, 0)` }
  }
  if (activePaneDrag.value === 'open-folders') {
    const progress = Math.min(1, openFoldersDragX.value / vw)
    return { transform: `translate3d(${Math.round(32 * progress)}px, 0, 0)` }
  }
  return undefined
})

const pane3Style = computed(() => {
  if (activePaneDrag.value === 'close-reader') {
    return { transform: `translate3d(${readerDragX.value}px, 0, 0)` }
  }
  return undefined
})

function resetPaneDrag() {
  activePaneDrag.value = 'none'
  readerDragX.value = 0
  foldersDragX.value = 0
  openFoldersDragX.value = 0
}

const readerSwipe = useHorizontalSwipe({
  canStart: (dx) => isMobileViewport() && mobilePane.value === 'reader' && dx > 0,
  onMove: (dx) => {
    activePaneDrag.value = 'close-reader'
    readerDragX.value = Math.max(0, Math.min(window.innerWidth, dx))
  },
  onEnd: (dx, vx) => {
    const shouldClose = dx > PANE_SWIPE_THRESHOLD || (vx > PANE_FLICK_VX && dx > PANE_FLICK_MIN_DX)
    resetPaneDrag()
    if (shouldClose) setMobilePane('list')
  },
  onCancel: resetPaneDrag,
})

const foldersSwipe = useHorizontalSwipe({
  canStart: (dx) => isMobileViewport() && mobilePane.value === 'folders' && dx < 0,
  onMove: (dx) => {
    activePaneDrag.value = 'close-folders'
    foldersDragX.value = Math.min(0, Math.max(-window.innerWidth, dx))
  },
  onEnd: (dx, vx) => {
    const shouldClose =
      dx < -PANE_SWIPE_THRESHOLD || (vx < -PANE_FLICK_VX && dx < -PANE_FLICK_MIN_DX)
    resetPaneDrag()
    if (shouldClose) setMobilePane('list')
  },
  onCancel: resetPaneDrag,
})

const listSwipe = useHorizontalSwipe({
  canStart: (dx) => {
    if (ptrActive) return false
    if (dx > 0) {
      return Boolean(swipedRowId.value) || (isMobileViewport() && mobilePane.value === 'list')
    }
    if (dx < 0) {
      return activeTouchRowId !== null || Boolean(swipedRowId.value)
    }
    return false
  },
  onMove: (dx) => {
    ptrTracking = false
    if (listSwipeMode === 'none') {
      if (dx > 0 && swipedRowId.value) {
        listSwipeMode = 'close-row'
        draggingRowId.value = swipedRowId.value
        listSwipeStartOffset = -ROW_ACTION_WIDTH
      } else if (dx > 0 && isMobileViewport() && mobilePane.value === 'list') {
        listSwipeMode = 'open-folders'
        activePaneDrag.value = 'open-folders'
      } else if (dx < 0 && activeTouchRowId) {
        if (swipedRowId.value && swipedRowId.value !== activeTouchRowId) {
          closeSwipedRow()
        }
        listSwipeMode = 'swipe-row'
        draggingRowId.value = activeTouchRowId
        listSwipeStartOffset = swipedRowId.value === activeTouchRowId ? -ROW_ACTION_WIDTH : 0
      } else {
        return
      }
    }

    if (listSwipeMode === 'open-folders') {
      openFoldersDragX.value = Math.max(0, Math.min(window.innerWidth, dx))
      return
    }
    const raw = listSwipeStartOffset + dx
    if (raw >= 0) {
      rowDragOffset.value = 0
    } else if (raw < -ROW_ACTION_WIDTH) {
      rowDragOffset.value = -ROW_ACTION_WIDTH - Math.round((-ROW_ACTION_WIDTH - raw) * 0.25)
    } else {
      rowDragOffset.value = raw
    }
  },
  onEnd: (dx, vx) => {
    const mode = listSwipeMode
    const rowId = draggingRowId.value
    const finalOffset = rowDragOffset.value
    listSwipeMode = 'none'
    draggingRowId.value = null
    rowDragOffset.value = 0
    suppressClickUntil = Date.now() + 260

    if (mode === 'open-folders') {
      const shouldOpen = dx > PANE_SWIPE_THRESHOLD || (vx > PANE_FLICK_VX && dx > PANE_FLICK_MIN_DX)
      resetPaneDrag()
      if (shouldOpen) setMobilePane('folders')
      return
    }
    if ((mode === 'swipe-row' || mode === 'close-row') && rowId) {
      const shouldOpen = finalOffset <= -56 || (vx < -PANE_FLICK_VX && finalOffset <= -24)
      if (shouldOpen) {
        if (rowCloseTimer) {
          clearTimeout(rowCloseTimer)
          rowCloseTimer = null
        }
        closingRowId.value = null
        swipedRowId.value = rowId
      } else if (swipedRowId.value === rowId) {
        closeSwipedRow()
      }
    }
  },
  onCancel: () => {
    listSwipeMode = 'none'
    draggingRowId.value = null
    rowDragOffset.value = 0
    resetPaneDrag()
  },
})

function onListTouchStart(e: TouchEvent, rowId: string | null) {
  activeTouchRowId = rowId
  listSwipeMode = 'none'
  onPtrStart(e)
  listSwipe.onTouchStart(e)
}

function onListTouchMove(e: TouchEvent) {
  listSwipe.onTouchMove(e)
  if (listSwipeMode === 'none') {
    onPtrMove(e)
  }
}

function onListTouchEnd() {
  listSwipe.onTouchEnd()
  onPtrEnd()
  activeTouchRowId = null
}

function onListTouchCancel() {
  listSwipe.onTouchCancel()
  onPtrCancel()
  activeTouchRowId = null
}

function onRowClick(id: string) {
  if (Date.now() < suppressClickUntil) return
  if (swipedRowId.value) {
    closeSwipedRow()
    return
  }
  openMsg(id)
}

// Mobile pull-to-refresh state on Pane 2 message list (GPU translate3d only).
const listScrollRef = ref<HTMLElement | null>(null)
const PTR_MAX = 84
const PTR_THRESHOLD = 52
const PTR_HOLD = 44
const ptrState = ref<'idle' | 'pulling' | 'ready' | 'refreshing' | 'done'>('idle')
const ptrOffset = ref(0)
const ptrDragging = ref(false)
let ptrStartY = 0
let ptrStartX = 0
let ptrTracking = false
let ptrActive = false
let ptrVibrated = false
let ptrUnmounted = false
let ptrCleanupTimer: ReturnType<typeof setTimeout> | null = null
let ptrStopWatch: (() => void) | null = null

function collapsePtr() {
  if (ptrState.value === 'idle' && ptrOffset.value === 0 && !ptrCleanupTimer) return
  if (ptrCleanupTimer) {
    clearTimeout(ptrCleanupTimer)
    ptrCleanupTimer = null
  }
  ptrOffset.value = 0
  ptrCleanupTimer = setTimeout(() => {
    ptrState.value = 'idle'
    ptrCleanupTimer = null
  }, 280)
}

function activeFolderAccountId(): string | null {
  if (mail.activeScope.type !== 'folder') return null
  const folderId = mail.activeScope.id
  for (const [accId, folders] of Object.entries(mail.foldersByAccount)) {
    if (folders.some((f) => f.id === folderId)) return accId
  }
  return null
}

function onPtrStart(e: TouchEvent) {
  if (e.touches.length !== 1 || ptrState.value === 'refreshing') return
  const el = listScrollRef.value
  if (!el || el.scrollTop > 0) return
  if (ptrCleanupTimer) {
    clearTimeout(ptrCleanupTimer)
    ptrCleanupTimer = null
  }
  ptrStartY = e.touches[0].clientY
  ptrStartX = e.touches[0].clientX
  ptrTracking = true
  ptrActive = false
  ptrVibrated = false
}

function onPtrMove(e: TouchEvent) {
  if (!ptrTracking || e.touches.length !== 1) return
  const el = listScrollRef.value
  if (!el) return
  const dy = e.touches[0].clientY - ptrStartY
  const dx = e.touches[0].clientX - ptrStartX
  if (!ptrActive) {
    if (el.scrollTop > 0 || dy <= 0 || Math.abs(dx) > dy) {
      ptrTracking = false
      return
    }
    if (dy < 8) return
    ptrActive = true
    ptrDragging.value = true
  }
  if (dy <= 0) {
    ptrOffset.value = 0
    ptrState.value = 'idle'
    return
  }
  if (e.cancelable) e.preventDefault()
  const damped = Math.min(PTR_MAX, Math.round(PTR_MAX * (1 - Math.exp(-dy / 135))))
  ptrOffset.value = damped
  if (damped >= PTR_THRESHOLD) {
    ptrState.value = 'ready'
    if (!ptrVibrated) {
      ptrVibrated = true
      navigator.vibrate?.(10)
    }
  } else {
    ptrState.value = 'pulling'
    ptrVibrated = false
  }
}

function onPtrEnd() {
  if (!ptrTracking) return
  ptrTracking = false
  const shouldRefresh = ptrActive && ptrOffset.value >= PTR_THRESHOLD
  ptrActive = false
  ptrDragging.value = false
  if (shouldRefresh) {
    void triggerPullRefresh()
  } else {
    collapsePtr()
  }
}

function onPtrCancel() {
  if (!ptrTracking && !ptrActive && !ptrDragging.value) return
  ptrTracking = false
  ptrActive = false
  ptrDragging.value = false
  collapsePtr()
}

async function triggerPullRefresh() {
  closeSwipedRow()
  if (ptrCleanupTimer) {
    clearTimeout(ptrCleanupTimer)
    ptrCleanupTimer = null
  }
  ptrState.value = 'refreshing'
  ptrOffset.value = PTR_HOLD
  const startedAt = Date.now()
  try {
    let syncTriggered = false
    const accId = activeFolderAccountId()
    const targetEnabled = accId
      ? mail.accounts.some((a) => a.id === accId && a.enabled)
      : mail.accounts.some((a) => a.enabled)
    if (targetEnabled) {
      await api.post(
        accId ? `/api/accounts/${encodeURIComponent(accId)}/sync` : '/api/accounts/sync-all',
      )
      mail.syncing = true
      syncTriggered = true
    }
    await Promise.all([mail.loadMessages(), mail.refreshSideCounts()])
    if (syncTriggered && mail.syncing && !ptrUnmounted) {
      await new Promise<void>((resolve) => {
        const timer = setTimeout(() => {
          ptrStopWatch?.()
          ptrStopWatch = null
          if (mail.syncing && !mail.syncStatus) mail.syncing = false
          resolve()
        }, 6000)
        ptrStopWatch = watch(
          () => mail.syncing,
          (syncing) => {
            if (!syncing) {
              clearTimeout(timer)
              ptrStopWatch?.()
              ptrStopWatch = null
              resolve()
            }
          },
        )
      })
      if (!ptrUnmounted) {
        await Promise.all([mail.loadMessages(), mail.refreshSideCounts()]).catch(() => {})
      }
    }
    if (ptrUnmounted) return
    const elapsed = Date.now() - startedAt
    if (elapsed < 420) {
      await new Promise((r) => setTimeout(r, 420 - elapsed))
    }
    if (ptrUnmounted) return
    ptrState.value = 'done'
    ptrCleanupTimer = setTimeout(collapsePtr, 450)
  } catch (e) {
    if (ptrUnmounted) return
    toast.error((e as Error).message || '刷新失败')
    collapsePtr()
  }
}

const selectedSummary = computed(
  () => mail.messages.find((m) => m.id === mail.selectedMessageId) || null,
)
const detailMatchesSelected = computed(() =>
  Boolean(mail.detail && mail.detail.detail.summary.id === mail.selectedMessageId),
)
const currentDetail = computed(() =>
  detailMatchesSelected.value ? mail.detail?.detail || null : null,
)
const headerSummary = computed(() => currentDetail.value?.summary || selectedSummary.value)
const sanitizedHtml = computed(() =>
  detailMatchesSelected.value ? mail.detail?.sanitized_html || null : null,
)

watch(
  () => mail.messages,
  () => {
    mail.prefetchTopMessages(theme.isDark)
  },
  { immediate: true },
)

watch(
  () => theme.isDark,
  (isDark) => {
    if (mail.selectedMessageId) {
      mail.openMessage(mail.selectedMessageId, allowRemoteImages.value, isDark).catch(() => {})
    }
  },
)

function openMsg(id: string) {
  allowRemoteImages.value = true
  aiSummary.value = null
  readerTab.value = 'body'
  mail.openMessage(id, true, theme.isDark).catch((e) => {
    toast.error((e as Error).message || '加载邮件失败')
    if (mail.selectedMessageId === id) {
      mail.selectedMessageId = null
      setMobilePane('list')
    }
  })
  setMobilePane('reader')
}

async function reloadRemoteImages() {
  if (!mail.selectedMessageId) return
  allowRemoteImages.value = true
  await mail.openMessage(mail.selectedMessageId, true, theme.isDark)
}

function openCompose(reply = false) {
  if (reply && currentDetail.value) {
    const s = currentDetail.value.summary
    composeInit.value = {
      to: s.from_addr,
      subject: s.subject.startsWith('Re:') ? s.subject : `Re: ${s.subject}`,
      body: `\n\n--- ${s.from_name || s.from_addr} 写道 ---\n${currentDetail.value.text_body}`,
      inReplyTo: s.message_id,
    }
  } else {
    composeInit.value = { to: '', subject: '', body: '', inReplyTo: null }
  }
  composeOpen.value = true
}

async function syncAll() {
  try {
    await api.post('/api/accounts/sync-all')
    mail.syncing = true
    toast.info('已开始同步全部邮箱')
  } catch (e) {
    toast.error((e as Error).message)
  }
}

const accountMenu = ref<{ account: Account; x: number; y: number } | null>(null)

function openAccountMenu(e: MouseEvent, acc: Account) {
  const x = Math.max(8, Math.min(e.clientX, window.innerWidth - 224))
  const y = Math.max(8, Math.min(e.clientY, window.innerHeight - 96))
  accountMenu.value = { account: acc, x, y }
}

function closeAccountMenu() {
  accountMenu.value = null
}

async function syncAccount(acc: Account) {
  closeAccountMenu()
  try {
    await api.post(`/api/accounts/${encodeURIComponent(acc.id)}/sync`)
    mail.syncing = true
    toast.info(`已开始同步「${acc.name}」`)
  } catch (e) {
    toast.error((e as Error).message)
  }
}

async function toggleFlag(id: string) {
  try {
    const res = await api.post<{ is_flagged: boolean }>(`/api/messages/${encodeURIComponent(id)}/flag`)
    const row = mail.messages.find((m) => m.id === id)
    if (row) row.is_flagged = res.is_flagged
    if (currentDetail.value?.summary.id === id) {
      currentDetail.value.summary.is_flagged = res.is_flagged
    }
    mail.updateCachedFlag(id, res.is_flagged)
  } catch (e) {
    toast.error((e as Error).message || '操作失败')
  }
}

async function toggleReadFromRow(id: string, currentRead: boolean) {
  closeSwipedRow()
  try {
    await mail.setReadState(id, !currentRead)
  } catch (e) {
    toast.error((e as Error).message || '操作失败')
  }
}

async function toggleFlagFromRow(id: string) {
  closeSwipedRow()
  await toggleFlag(id)
}

async function trashMessage(id: string) {
  try {
    await api.del(`/api/messages/${encodeURIComponent(id)}`)
    toast.success('已移入废纸篓')
    mail.evictMessageCache(id)
    mail.invalidateListCache()
    if (swipedRowId.value === id) closeSwipedRow()
    if (mail.selectedMessageId === id) {
      mail.detail = null
      mail.selectedMessageId = null
      setMobilePane('list')
    }
    await mail.loadMessages()
    await mail.refreshSideCounts()
  } catch (e) {
    toast.error((e as Error).message || '删除失败')
  }
}

async function trashSelected() {
  const id = mail.selectedMessageId
  if (!id) return
  await trashMessage(id)
}

async function batchAction(action: string, targetFolderId?: string) {
  const ids = Array.from(mail.selectedIds)
  if (ids.length === 0) return
  await api.post('/api/messages/batch', { ids, action, target_folder_id: targetFolderId })
  ids.forEach((id) => mail.evictMessageCache(id))
  mail.invalidateListCache()
  toast.success(`已处理 ${ids.length} 封邮件`)
  await mail.loadMessages()
  await mail.refreshSideCounts()
}

function toggleSelectAll() {
  if (mail.selectedIds.size === mail.messages.length && mail.messages.length > 0) {
    mail.selectedIds = new Set()
  } else {
    mail.selectedIds = new Set(mail.messages.map((m) => m.id))
  }
}

function toggleRow(id: string) {
  const next = new Set(mail.selectedIds)
  if (next.has(id)) next.delete(id)
  else next.add(id)
  mail.selectedIds = next
}

async function runSearch() {
  mail.page = 1
  await mail.loadMessages()
}

function onSearchKey(e: KeyboardEvent) {
  if (isSafeEnter(e)) runSearch()
}

async function createFolderPrompt(accId: string) {
  const name = window.prompt('请输入新文件夹名称：')
  if (!name?.trim()) return
  try {
    await api.post(`/api/accounts/${accId}/folders`, { name: name.trim() })
    await mail.loadFolders(accId)
    toast.success('文件夹已创建')
  } catch (e) {
    toast.error((e as Error).message)
  }
}

async function runAiSummary() {
  if (!currentDetail.value) return
  aiLoading.value = true
  try {
    const res = await api.post<{ output: string; model_label: string }>('/api/ai/assist', {
      kind: 'summarize',
      subject: currentDetail.value.summary.subject,
      body: currentDetail.value.text_body,
    })
    aiSummary.value = { modelLabel: res.model_label, content: res.output }
  } catch (e) {
    toast.error((e as Error).message)
  } finally {
    aiLoading.value = false
  }
}

function onHotkeys(e: KeyboardEvent) {
  if (e.key === 'Escape' && accountMenu.value) {
    closeAccountMenu()
    return
  }
  const tag = (e.target as HTMLElement | null)?.tagName
  if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT') return
  if (e.key === 'j' || e.key === 'k') {
    const idx = mail.messages.findIndex((m) => m.id === mail.selectedMessageId)
    const nextIdx =
      e.key === 'j'
        ? Math.min(mail.messages.length - 1, idx + 1)
        : Math.max(0, idx <= 0 ? 0 : idx - 1)
    if (mail.messages[nextIdx]) openMsg(mail.messages[nextIdx].id)
  }
}

onMounted(() => {
  window.addEventListener('keydown', onHotkeys)
  window.addEventListener('pointerdown', closeAccountMenu)
  window.addEventListener('resize', closeAccountMenu)
})
onUnmounted(() => {
  ptrUnmounted = true
  if (ptrCleanupTimer) clearTimeout(ptrCleanupTimer)
  if (rowCloseTimer) clearTimeout(rowCloseTimer)
  ptrStopWatch?.()
  window.removeEventListener('keydown', onHotkeys)
  window.removeEventListener('pointerdown', closeAccountMenu)
  window.removeEventListener('resize', closeAccountMenu)
})
</script>

<template>
  <div class="relative h-full flex bg-surface-1 overflow-hidden">
    <!-- Full-viewport onboarding when no accounts are bound (mobile & desktop) -->
    <div
      v-if="mail.bootstrapped && mail.accounts.length === 0"
      class="flex-1 h-full flex items-center justify-center p-6 bg-surface-0"
    >
      <div class="w-full max-w-md bg-surface-1 rounded-outer hairline p-7 text-center space-y-4">
        <div class="w-12 h-12 mx-auto rounded-full bg-accent-soft text-accent flex items-center justify-center">
          <MailIcon :size="24" />
        </div>
        <div class="space-y-1.5">
          <h2 class="text-base font-semibold text-ink-primary">还没有绑定邮箱账号</h2>
          <p class="text-xs text-ink-muted leading-relaxed">
            输入任意邮箱地址即可自动识别服务器参数并引导完成配置（支持 QQ、163/126、企业邮箱、Gmail、Outlook、iCloud 等）
          </p>
        </div>
        <AppButton variant="primary" class="px-6 h-10" @click="wizardOpen = true">
          <Plus :size="16" />
          添加邮箱账号
        </AppButton>
      </div>
    </div>

    <template v-else>
    <!-- Pane 1: Folder Sidebar -->
    <aside
      class="absolute inset-0 z-20 md:static md:z-auto w-full md:w-60 shrink-0 h-full flex flex-col bg-surface-2 hairline-r overflow-hidden will-change-transform md:transition-none md:transform-none"
      :class="[
        activePaneDrag === 'close-folders' || activePaneDrag === 'open-folders' ? '' : 'pane-slide',
        mobilePane === 'folders'
          ? 'translate-x-0 opacity-100 shadow-2xl md:shadow-none pointer-events-auto'
          : '-translate-x-full opacity-95 pointer-events-none md:translate-x-0 md:opacity-100 md:pointer-events-auto',
      ]"
      :style="pane1Style"
      @touchstart.passive="foldersSwipe.onTouchStart"
      @touchmove="foldersSwipe.onTouchMove"
      @touchend.passive="foldersSwipe.onTouchEnd"
      @touchcancel.passive="foldersSwipe.onTouchCancel"
    >
      <div class="p-3 hairline-b space-y-2">
        <div class="flex items-center gap-1.5">
          <AppButton variant="primary" size="sm" class="flex-1" @click="openCompose(false)">
            <PenSquare :size="14" />
            写邮件
          </AppButton>
          <AppButton size="sm" :loading="mail.syncing" @click="syncAll">
            <RefreshCw :size="14" />
            收取
          </AppButton>
        </div>
        <button
          class="w-full h-8 px-2.5 rounded-inner text-xs text-ink-secondary hover:bg-surface-3 hover:text-ink-primary flex items-center justify-center gap-1"
          @click="wizardOpen = true"
        >
          <Plus :size="14" />
          添加邮箱账号
        </button>
      </div>

      <div class="flex-1 overflow-y-auto p-2 space-y-4" @scroll.passive="closeAccountMenu">
        <!-- Saved Searches -->
        <div>
          <div class="px-2.5 py-1 text-[11px] font-medium text-ink-muted flex items-center gap-1.5">
            <Search :size="12" />
            搜索文件夹
          </div>
          <button
            class="w-full px-2.5 py-1.5 rounded-inner text-xs flex items-center justify-between transition-colors"
            :class="
              mail.activeScope.type === 'saved' && mail.activeScope.id === 'today_unread'
                ? 'bg-accent-soft text-accent font-medium'
                : 'text-ink-secondary hover:bg-surface-3'
            "
            @click="mail.setScope({ type: 'saved', id: 'today_unread', title: '今天未读' }); setMobilePane('list')"
          >
            <span class="inline-flex items-center gap-2"><MailIcon :size="14" />今天未读</span>
            <span class="tabular-nums">{{ mail.todayUnreadCount }}</span>
          </button>
          <button
            class="w-full px-2.5 py-1.5 rounded-inner text-xs flex items-center justify-between transition-colors"
            :class="
              mail.activeScope.type === 'saved' && mail.activeScope.id === 'unreplied_3d'
                ? 'bg-accent-soft text-accent font-medium'
                : 'text-ink-secondary hover:bg-surface-3'
            "
            @click="mail.setScope({ type: 'saved', id: 'unreplied_3d', title: '三天内未回复' }); setMobilePane('list')"
          >
            <span class="inline-flex items-center gap-2"><Clock :size="14" />三天内未回复</span>
            <span class="tabular-nums">{{ mail.unreplied3dCount }}</span>
          </button>
        </div>

        <!-- Tags -->
        <div v-if="mail.tags.length">
          <div class="px-2.5 py-1 text-[11px] font-medium text-ink-muted flex items-center gap-1.5">
            <TagIcon :size="12" />
            邮件标签
          </div>
          <button
            v-for="tag in mail.tags"
            :key="tag.id"
            class="w-full px-2.5 py-1.5 rounded-inner text-xs flex items-center gap-2 transition-colors"
            :class="
              mail.activeScope.type === 'tag' && mail.activeScope.id === tag.id
                ? 'bg-accent-soft text-accent font-medium'
                : 'text-ink-secondary hover:bg-surface-3'
            "
            @click="mail.setScope({ type: 'tag', id: tag.id, title: tag.name }); setMobilePane('list')"
          >
            <span class="w-2.5 h-2.5 rounded-full shrink-0" :style="{ backgroundColor: tag.color }" />
            <span class="truncate">{{ tag.name }}</span>
          </button>
        </div>

        <!-- Accounts & Folders -->
        <div v-if="mail.accounts.length === 0" class="mx-1 p-3.5 rounded-outer bg-surface-1 hairline space-y-2.5">
          <div class="text-xs font-semibold text-ink-primary">尚未绑定邮箱</div>
          <p class="text-[11px] text-ink-muted leading-relaxed">
            添加 QQ、163、Gmail、Outlook 或企业邮箱开始收发。
          </p>
          <AppButton variant="primary" size="sm" class="w-full" @click="wizardOpen = true">
            添加邮箱账号
          </AppButton>
        </div>

        <div
          v-for="acc in mail.accounts"
          :key="acc.id"
          class="space-y-0.5"
          @contextmenu.prevent="openAccountMenu($event, acc)"
        >
          <div
            class="px-1 py-1 rounded-inner flex items-center gap-1 text-[11px] font-semibold transition-colors"
            :class="[
              accountMenu?.account.id === acc.id
                ? 'bg-surface-3/80 text-ink-primary'
                : isAccountCollapsed(acc.id) && isAccountActive(acc.id)
                  ? 'bg-accent-soft text-accent'
                  : 'text-ink-primary hover:bg-surface-3/60',
            ]"
          >
            <button
              type="button"
              class="w-6 h-6 rounded flex items-center justify-center text-ink-muted hover:text-ink-primary shrink-0"
              :aria-expanded="!isAccountCollapsed(acc.id)"
              :title="isAccountCollapsed(acc.id) ? '展开文件夹' : '折叠文件夹'"
              @click.stop="toggleAccountCollapse(acc.id)"
            >
              <ChevronRight
                :size="13"
                class="transition-transform duration-150"
                :class="isAccountCollapsed(acc.id) ? '' : 'rotate-90'"
              />
            </button>
            <button
              type="button"
              class="flex-1 min-w-0 text-left truncate py-0.5"
              @click="openAccountInbox(acc.id)"
            >
              {{ acc.name }}
            </button>
            <span
              v-if="isAccountCollapsed(acc.id) && accountUnreadBadge(acc) > 0"
              class="tabular-nums text-[11px] font-semibold text-accent px-1 shrink-0"
            >
              {{ accountUnreadBadge(acc) }}
            </span>
            <button
              type="button"
              class="w-6 h-6 rounded flex items-center justify-center text-ink-muted hover:text-accent shrink-0"
              title="新建文件夹"
              @click.stop="createFolderPrompt(acc.id)"
            >
              <FolderPlus :size="13" />
            </button>
          </div>
          <div v-show="!isAccountCollapsed(acc.id)" class="space-y-0.5 pl-3">
            <button
              v-for="fld in mail.foldersByAccount[acc.id] || []"
              :key="fld.id"
              class="w-full px-2.5 py-1.5 rounded-inner text-xs flex items-center justify-between transition-colors"
              :class="
                mail.activeScope.type === 'folder' && mail.activeScope.id === fld.id
                  ? 'bg-accent-soft text-accent font-medium'
                  : 'text-ink-secondary hover:bg-surface-3'
              "
              @click="mail.setScope({ type: 'folder', id: fld.id, title: fld.name }); setMobilePane('list')"
            >
              <span class="truncate">{{ fld.name }}</span>
              <span v-if="fld.unread_count > 0" class="tabular-nums font-semibold text-accent">
                {{ fld.unread_count }}
              </span>
            </button>
          </div>
        </div>
      </div>

      <div v-if="mail.syncStatus" class="px-3 py-2 text-[11px] text-accent hairline-t truncate">
        {{ mail.syncStatus }}
      </div>
    </aside>

    <!-- Pane 2: Message List -->
    <section
      class="relative z-10 md:static md:z-auto w-full md:w-80 lg:w-96 shrink-0 h-full flex flex-col bg-surface-1 hairline-r overflow-hidden md:transition-none md:transform-none"
      :class="[
        activePaneDrag !== 'none' ? '' : 'pane-slide',
        mobilePane === 'reader'
          ? '-translate-x-8 opacity-90 md:translate-x-0 md:opacity-100'
          : mobilePane === 'folders'
            ? 'translate-x-8 opacity-90 md:translate-x-0 md:opacity-100'
            : 'translate-x-0 opacity-100',
      ]"
      :style="pane2Style"
    >
      <div class="p-2.5 hairline-b space-y-2">
        <div class="flex items-center gap-1.5">
          <button
            class="md:hidden min-h-[32px] px-2.5 py-1 rounded-inner bg-surface-3 active:bg-surface-2 active:scale-95 transition-[background-color,transform] duration-150 text-xs shrink-0"
            @click="setMobilePane('folders')"
          >
            文件夹
          </button>
          <div class="relative flex-1">
            <Search :size="14" class="absolute left-2.5 top-2.5 text-ink-muted pointer-events-none" />
            <input
              v-model="mail.searchQuery"
              placeholder="查找邮件（支持中文全文搜索）"
              class="w-full h-8 pl-8 pr-2.5 rounded-inner text-xs bg-surface-2 text-ink-primary placeholder:text-ink-muted hairline input-focus"
              @compositionend="onCompositionEnd"
              @keydown="onSearchKey"
            />
          </div>
          <AppButton size="sm" variant="ghost" @click="runSearch">搜索</AppButton>
        </div>

        <div class="flex items-center justify-between gap-1 text-xs">
          <div class="flex items-center gap-1">
            <button
              v-for="f in ([['all', '全部'], ['unread', '未读'], ['flagged', '旗标']] as const)"
              :key="f[0]"
              class="px-2 py-1 rounded-inner transition-[background-color,color,transform] duration-150 active:scale-95"
              :class="mail.filter === f[0] ? 'bg-accent-soft text-accent font-medium' : 'text-ink-secondary hover:bg-surface-3'"
              @click="mail.filter = f[0]; mail.loadMessages()"
            >
              {{ f[1] }}
            </button>
            <button
              class="px-2 py-1 rounded-inner transition-[background-color,color,transform] duration-150 active:scale-95"
              :class="mail.threaded ? 'bg-accent-soft text-accent font-medium' : 'text-ink-secondary hover:bg-surface-3'"
              @click="mail.threaded = !mail.threaded; mail.loadMessages()"
            >
              {{ mail.threaded ? '会话' : '列表' }}
            </button>
          </div>
        </div>

        <div class="flex items-center justify-between gap-2 h-7 text-[11px] text-ink-muted tabular-nums">
          <label class="flex items-center gap-2 pl-0.5 min-w-0 cursor-pointer select-none">
            <input
              type="checkbox"
              class="rounded shrink-0"
              :checked="mail.messages.length > 0 && mail.selectedIds.size === mail.messages.length"
              :indeterminate="mail.selectedIds.size > 0 && mail.selectedIds.size < mail.messages.length"
              :disabled="mail.messages.length === 0"
              aria-label="全选当前页邮件"
              @change="toggleSelectAll"
            />
            <span class="truncate">
              {{ mail.selectedIds.size > 0 ? `已选 ${mail.selectedIds.size}` : `${mail.activeScope.title} · 共 ${mail.total} 封` }}
            </span>
          </label>
          <div v-if="mail.selectedIds.size > 0" class="flex items-center gap-1 shrink-0">
            <button
              class="px-2 py-0.5 rounded-inner text-xs text-ink-secondary hover:bg-surface-3 active:bg-surface-2 whitespace-nowrap"
              @click="batchAction('mark_read')"
            >
              已读
            </button>
            <button
              class="px-2 py-0.5 rounded-inner text-xs text-ink-secondary hover:bg-surface-3 active:bg-surface-2 whitespace-nowrap"
              @click="batchAction('flag')"
            >
              旗标
            </button>
            <button
              class="px-2 py-0.5 rounded-inner text-xs text-red-600 dark:text-red-400 hover:bg-surface-3 active:bg-surface-2 whitespace-nowrap"
              @click="batchAction('trash')"
            >
              删除
            </button>
          </div>
          <div v-else class="flex items-center gap-2 shrink-0">
            <button :disabled="mail.page <= 1" class="disabled:opacity-40" @click="mail.page--; mail.loadMessages()">上一页</button>
            <span>{{ mail.page }}</span>
            <button
              :disabled="mail.page * mail.pageSize >= mail.total"
              class="disabled:opacity-40"
              @click="mail.page++; mail.loadMessages()"
            >
              下一页
            </button>
          </div>
        </div>
      </div>

      <div class="relative flex-1 min-h-0 overflow-hidden bg-surface-0">
        <!-- Mobile Pull-to-Refresh Indicator -->
        <div
          v-show="ptrOffset > 0 || ptrState !== 'idle'"
          class="absolute inset-x-0 top-0 h-11 flex items-center justify-center gap-1.5 text-xs text-ink-muted pointer-events-none select-none z-0 transition-opacity duration-150"
          :style="{
            opacity: ptrState === 'refreshing' || ptrState === 'done' ? 1 : Math.min(1, ptrOffset / 34),
          }"
        >
          <Loader2 v-if="ptrState === 'refreshing'" :size="15" class="animate-spin text-accent shrink-0" />
          <Check v-else-if="ptrState === 'done'" :size="15" class="text-emerald-500 shrink-0" />
          <ArrowDown
            v-else
            :size="15"
            class="transition-transform duration-200 shrink-0"
            :class="ptrState === 'ready' ? 'rotate-180 text-accent scale-110' : 'text-ink-muted'"
          />
          <span class="truncate max-w-[240px]" :class="ptrState === 'ready' ? 'text-accent font-medium' : ''">
            {{
              ptrState === 'refreshing'
                ? mail.syncStatus || '正在收取新邮件…'
                : ptrState === 'done'
                  ? '已刷新'
                  : ptrState === 'ready'
                    ? '松手立即收取'
                    : '下拉刷新邮件'
            }}
          </span>
        </div>

        <div
          ref="listScrollRef"
          class="relative z-10 h-full overflow-y-auto overflow-x-hidden overscroll-y-contain bg-surface-1 divide-y divide-[var(--border-hairline)]"
          :class="ptrDragging ? '' : 'pane-slide'"
          :style="ptrState !== 'idle' || ptrOffset > 0 ? { transform: `translate3d(0, ${ptrOffset}px, 0)` } : undefined"
          @scroll.passive="closeSwipedRow"
          @touchstart.passive="onListTouchStart($event, null)"
          @touchmove="onListTouchMove"
          @touchend.passive="onListTouchEnd"
          @touchcancel.passive="onListTouchCancel"
        >
          <AppEmptyState
            v-if="!mail.loadingList && mail.messages.length === 0"
            title="暂无匹配的邮件"
            description="尝试切换文件夹、清空搜索词，或下拉刷新同步最新邮件。"
          />
          <div
            v-for="m in mail.messages"
            :key="m.id"
            class="relative overflow-hidden bg-surface-1"
            @touchstart.passive.stop="onListTouchStart($event, m.id)"
          >
            <!-- On-demand Swipe Quick Actions (mounted only while swiping/open/closing) -->
            <div
              v-if="swipedRowId === m.id || draggingRowId === m.id || closingRowId === m.id"
              class="absolute inset-y-0 right-0 flex items-stretch z-0"
              :style="{ width: `${ROW_ACTION_WIDTH}px` }"
            >
              <button
                type="button"
                class="flex-1 bg-blue-600 text-white text-[11px] font-medium flex flex-col items-center justify-center gap-0.5 active:opacity-85"
                @click.stop="toggleReadFromRow(m.id, m.is_read)"
              >
                <MailOpen v-if="!m.is_read" :size="15" />
                <MailIcon v-else :size="15" />
                <span>{{ m.is_read ? '未读' : '已读' }}</span>
              </button>
              <button
                type="button"
                class="flex-1 bg-amber-500 text-white text-[11px] font-medium flex flex-col items-center justify-center gap-0.5 active:opacity-85"
                @click.stop="toggleFlagFromRow(m.id)"
              >
                <Flag :size="15" :class="m.is_flagged ? 'fill-white' : ''" />
                <span>{{ m.is_flagged ? '取消' : '旗标' }}</span>
              </button>
              <button
                type="button"
                class="flex-1 bg-red-600 text-white text-[11px] font-medium flex flex-col items-center justify-center gap-0.5 active:opacity-85"
                @click.stop="trashMessage(m.id)"
              >
                <Trash2 :size="15" />
                <span>删除</span>
              </button>
            </div>

            <div
              class="relative z-10 px-3 py-2.5 cursor-pointer select-none bg-surface-1 hover:bg-surface-2 active:bg-surface-3"
              :class="[
                draggingRowId === m.id ? '' : 'pane-slide transition-[background-color,transform] duration-150',
                mail.selectedMessageId === m.id ? 'bg-accent-soft/70' : '',
              ]"
              :style="rowSlideStyle(m.id)"
              @click="onRowClick(m.id)"
            >
              <div class="flex items-center gap-2">
                <input
                  type="checkbox"
                  :checked="mail.selectedIds.has(m.id)"
                  class="rounded shrink-0"
                  @click.stop="toggleRow(m.id)"
                />
                <span
                  class="w-1.5 h-1.5 rounded-full shrink-0 transition-[opacity,transform,background-color] duration-200"
                  :class="m.is_read ? 'bg-transparent opacity-0 scale-0' : 'bg-accent opacity-100 scale-100'"
                />
                <span class="text-xs truncate flex-1" :class="m.is_read ? 'text-ink-secondary' : 'font-semibold text-ink-primary'">
                  {{ m.from_name || m.from_addr }}
                </span>
                <span class="text-[11px] text-ink-muted tabular-nums shrink-0">
                  {{ formatTimeShort(m.sent_at) }}
                </span>
              </div>
              <div class="mt-1 pl-6 flex items-center gap-1.5">
                <span class="text-xs truncate flex-1" :class="m.is_read ? 'text-ink-primary' : 'font-semibold text-ink-primary'">
                  {{ m.subject || '(无主题)' }}
                </span>
                <Paperclip v-if="m.has_attachments" :size="12" class="text-ink-muted shrink-0" />
                <Flag
                  :size="12"
                  class="shrink-0 transition-transform duration-150 active:scale-125"
                  :class="m.is_flagged ? 'text-amber-500 fill-amber-500' : 'text-ink-muted/40 hover:text-amber-500'"
                  @click.stop="toggleFlag(m.id)"
                />
              </div>
              <p class="mt-0.5 pl-6 text-[11px] text-ink-muted truncate">{{ m.snippet }}</p>
              <div v-if="m.tags.length || m.track_status !== 'none' || (mail.threadCounts[m.thread_id] || 0) > 1" class="mt-1 pl-6 flex flex-wrap gap-1">
                <AppBadge v-if="(mail.threadCounts[m.thread_id] || 0) > 1" tone="blue">
                  {{ mail.threadCounts[m.thread_id] }} 封会话
                </AppBadge>
                <AppBadge v-if="m.track_status !== 'none'" tone="green">
                  {{ trackStatusLabel(m.track_status) }}
                </AppBadge>
                <span
                  v-for="t in m.tags"
                  :key="t.id"
                  class="inline-flex items-center px-1.5 py-0.5 rounded text-[10px] text-white"
                  :style="{ backgroundColor: t.color }"
                >
                  {{ t.name }}
                </span>
              </div>
            </div>
          </div>
        </div>
      </div>
    </section>

    <!-- Pane 3: Reader -->
    <section
      class="absolute inset-0 z-20 md:static md:z-auto flex-1 min-w-0 h-full flex flex-col bg-surface-1 overflow-hidden will-change-transform md:transition-none md:transform-none"
      :class="[
        activePaneDrag === 'close-reader' ? '' : 'pane-slide',
        mobilePane === 'reader'
          ? 'translate-x-0 opacity-100 shadow-2xl md:shadow-none pointer-events-auto'
          : 'translate-x-full opacity-95 pointer-events-none md:translate-x-0 md:opacity-100 md:pointer-events-auto',
      ]"
      :style="pane3Style"
      @touchstart.passive="readerSwipe.onTouchStart"
      @touchmove="readerSwipe.onTouchMove"
      @touchend.passive="readerSwipe.onTouchEnd"
      @touchcancel.passive="readerSwipe.onTouchCancel"
    >
      <div v-if="!headerSummary" class="flex-1 flex items-center justify-center">
        <AppEmptyState
          title="欢迎使用 RustMail"
          description="从左侧列表选择一封邮件阅读，支持沙箱高保真 HTML 预览与明暗主题联动。"
        />
      </div>

      <template v-else>
        <div class="px-3.5 py-2.5 md:px-5 md:py-3.5 hairline-b space-y-2 md:space-y-2.5 shrink-0">
          <div class="grid grid-cols-[auto_1fr] md:grid-cols-[1fr_auto] items-center md:items-start gap-x-2 gap-y-2.5">
            <button
              class="md:hidden inline-flex items-center gap-0.5 min-h-[36px] px-2 -ml-1 rounded-inner text-xs font-medium text-accent active:bg-surface-3 active:scale-95 transition-[background-color,transform] duration-150 whitespace-nowrap"
              @click="setMobilePane('list')"
            >
              <ChevronLeft :size="16" />
              返回列表
            </button>

            <div class="flex items-center justify-end gap-1 sm:gap-1.5 shrink-0 md:col-start-2 md:row-start-1">
              <AppButton size="sm" variant="primary" :disabled="!currentDetail" @click="openCompose(true)">
                <Reply :size="14" />回复
              </AppButton>
              <AppButton size="sm" :loading="aiLoading" :disabled="!currentDetail" @click="runAiSummary">
                <Sparkles :size="14" />AI 摘要
              </AppButton>
              <AppButton size="sm" variant="ghost" @click="toggleFlag(headerSummary.id)">
                <Flag
                  :size="14"
                  :class="headerSummary.is_flagged ? 'text-amber-500 fill-amber-500' : ''"
                />
              </AppButton>
              <AppButton size="sm" variant="ghost" :disabled="!currentDetail" @click="trashSelected">
                <Trash2 :size="14" />
              </AppButton>
            </div>

            <div class="col-span-2 md:col-span-1 md:col-start-1 md:row-start-1 min-w-0">
              <h2 class="text-base font-semibold text-ink-primary prose-pretty break-words">
                {{ headerSummary.subject || '(无主题)' }}
              </h2>
              <div class="mt-1.5 text-xs text-ink-secondary flex flex-wrap gap-x-3 gap-y-1 break-all">
                <span>发件人：{{ headerSummary.from_name }} &lt;{{ headerSummary.from_addr }}&gt;</span>
                <span>收件人：{{ headerSummary.to_addrs.join(', ') }}</span>
                <span class="tabular-nums">{{ formatDateTime(headerSummary.sent_at) }}</span>
              </div>
            </div>
          </div>

          <div class="flex flex-wrap items-center gap-2 text-xs">
            <button
              v-for="tab in ([['body', '正文'], ['plain', '纯文本'], ['corr', `往来 (${detailMatchesSelected ? mail.detail?.correspondence.length || 0 : 0})`], ['track', `追踪 (${currentDetail?.track_events.length || 0})`]] as const)"
              :key="tab[0]"
              class="px-2.5 py-1 rounded-inner transition-[background-color,color,transform] duration-150 active:scale-95"
              :class="readerTab === tab[0] ? 'bg-accent-soft text-accent font-medium' : 'text-ink-secondary hover:bg-surface-3'"
              @click="readerTab = tab[0]"
            >
              {{ tab[1] }}
            </button>
          </div>

          <div
            v-if="detailMatchesSelected && (mail.detail?.blocked_remote_images || 0) > 0 && !allowRemoteImages && readerTab === 'body'"
            class="px-3 py-2 rounded-inner bg-amber-500/10 text-amber-800 dark:text-amber-300 text-xs flex flex-wrap items-center justify-between gap-2"
          >
            <span>已拦截 {{ mail.detail?.blocked_remote_images }} 张外部图片以保护隐私。</span>
            <button class="underline font-medium shrink-0" @click="reloadRemoteImages">通过服务器代理加载图片</button>
          </div>

          <Transition name="fade-up">
            <div
              v-if="aiSummary"
              class="rounded-inner bg-accent-soft/80 hairline overflow-hidden"
            >
              <div class="px-3 py-1.5 flex items-center justify-between gap-2 text-[11px] hairline-b">
                <span class="inline-flex items-center gap-1 font-medium text-accent min-w-0">
                  <Sparkles :size="12" class="shrink-0" />
                  <span>AI 摘要</span>
                  <span class="text-ink-muted font-normal truncate">· {{ aiSummary.modelLabel }}</span>
                </span>
                <button
                  type="button"
                  class="p-0.5 rounded text-ink-muted hover:text-ink-primary hover:bg-surface-3/60 shrink-0"
                  aria-label="收起 AI 摘要"
                  @click="aiSummary = null"
                >
                  <X :size="13" />
                </button>
              </div>
              <div class="px-3 py-2.5 md-body max-h-60 overflow-y-auto" v-html="renderMarkdown(aiSummary.content)" />
            </div>
          </Transition>
        </div>

        <div
          v-if="!detailMatchesSelected || !currentDetail"
          class="flex-1 min-h-0 p-5 space-y-3 overflow-hidden"
        >
            <div class="flex items-center gap-2 text-xs text-ink-muted">
              <Loader2 :size="15" class="animate-spin text-accent" />
              <span>正在加载邮件正文…</span>
            </div>
            <div class="space-y-2.5 pt-2 animate-pulse">
              <div class="h-3.5 w-3/4 rounded bg-surface-3" />
              <div class="h-3.5 w-full rounded bg-surface-3" />
              <div class="h-3.5 w-5/6 rounded bg-surface-3" />
              <div class="h-28 w-full rounded-outer bg-surface-2 mt-4" />
            </div>
          </div>

          <div
            v-else
            class="flex-1 min-h-0 flex flex-col"
            :class="readerTab === 'body' && sanitizedHtml ? 'overflow-hidden' : 'overflow-y-auto'"
          >
            <!-- Sandboxed HTML Email Reader (no allow-scripts, no allow-same-origin) -->
            <iframe
              v-if="readerTab === 'body' && sanitizedHtml"
              class="w-full flex-1 min-h-0 border-0"
              sandbox="allow-popups allow-popups-to-escape-sandbox"
              referrerpolicy="no-referrer"
              :srcdoc="sanitizedHtml"
              title="邮件正文"
            />
            <pre
              v-else-if="readerTab === 'body' || readerTab === 'plain'"
              class="p-5 text-sm text-ink-primary whitespace-pre-wrap font-sans leading-relaxed"
            >{{ currentDetail.text_body }}</pre>

            <div v-else-if="readerTab === 'corr'" class="p-4 space-y-2">
              <div
                v-for="c in mail.detail?.correspondence || []"
                :key="c.id"
                class="p-3 rounded-inner bg-surface-2 hairline cursor-pointer hover:bg-surface-3 active:scale-[0.99] transition-[background-color,transform] duration-150"
                @click="openMsg(c.id)"
              >
                <div class="flex justify-between text-xs">
                  <span class="font-medium">{{ c.subject }}</span>
                  <span class="text-ink-muted tabular-nums">{{ formatDateTime(c.sent_at) }}</span>
                </div>
                <p class="text-xs text-ink-muted mt-1 truncate">{{ c.snippet }}</p>
              </div>
            </div>

            <div v-else class="p-4 space-y-2">
              <AppEmptyState v-if="currentDetail.track_events.length === 0" title="暂无追踪事件" />
              <div
                v-for="ev in currentDetail.track_events"
                :key="ev.id"
                class="p-3 rounded-inner bg-surface-2 hairline text-xs flex items-start justify-between gap-3"
              >
                <div>
                  <div class="font-medium text-ink-primary">
                    {{ ev.kind }}
                    <span v-if="ev.is_privacy_proxy" class="text-amber-600">（隐私代理预加载）</span>
                  </div>
                  <div class="text-ink-muted mt-0.5">{{ ev.detail || ev.user_agent || '—' }}</div>
                </div>
                <div class="text-right text-ink-muted tabular-nums shrink-0">
                  <div>{{ formatDateTime(ev.occurred_at) }}</div>
                  <div v-if="ev.ip">{{ ev.ip }}</div>
                </div>
              </div>
            </div>
          </div>

        <div
          v-if="detailMatchesSelected && currentDetail && currentDetail.attachments.length"
          class="px-5 py-2.5 bg-surface-2 hairline-t flex flex-wrap items-center gap-2 shrink-0"
        >
          <Paperclip :size="14" class="text-ink-muted" />
          <a
            v-for="att in currentDetail.attachments"
            :key="att.id"
            :href="`/api/attachments/${encodeURIComponent(att.id)}/download`"
            class="px-2.5 py-1 rounded-inner bg-surface-1 hairline text-xs text-ink-primary hover:border-accent"
          >
            {{ middleTruncate(att.filename) }}
          </a>
        </div>
      </template>
    </section>
    </template>

    <AccountWizardModal :open="wizardOpen" @close="wizardOpen = false" @saved="mail.loadBootstrap()" />
    <ComposeModal
      :open="composeOpen"
      :initial-to="composeInit.to"
      :initial-subject="composeInit.subject"
      :initial-body="composeInit.body"
      :in-reply-to="composeInit.inReplyTo"
      @close="composeOpen = false"
      @sent="mail.loadMessages()"
    />

    <Teleport to="body">
      <Transition name="fade-up">
        <div
          v-if="accountMenu"
          role="menu"
          class="fixed w-52 rounded-outer bg-surface-1 hairline shadow-lg overflow-hidden py-1"
          :style="{
            left: `${accountMenu.x}px`,
            top: `${accountMenu.y}px`,
            zIndex: 'var(--z-popover)',
          }"
          @pointerdown.stop
          @contextmenu.prevent
        >
          <div class="px-3 py-1.5 hairline-b">
            <div class="text-xs font-semibold text-ink-primary truncate">
              {{ accountMenu.account.name }}
            </div>
            <div class="text-[11px] text-ink-muted truncate">
              {{ accountMenu.account.email }}
            </div>
          </div>
          <button
            type="button"
            role="menuitem"
            class="w-full px-3 py-2 text-left text-xs text-ink-primary hover:bg-surface-2 active:bg-surface-3 flex items-center gap-2 transition-colors"
            @click="syncAccount(accountMenu.account)"
          >
            <RefreshCw :size="14" class="text-accent shrink-0" />
            <span>拉取此邮箱邮件</span>
          </button>
        </div>
      </Transition>
    </Teleport>
  </div>
</template>
