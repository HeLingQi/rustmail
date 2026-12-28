<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { api } from '@/api/client'
import { useToastStore } from '@/stores/toast'
import AppButton from '@/components/atoms/AppButton.vue'
import AppInput from '@/components/atoms/AppInput.vue'
import AppModal from '@/components/atoms/AppModal.vue'
import AppEmptyState from '@/components/atoms/AppEmptyState.vue'
import { formatDateTime } from '@/utils/format'
import type { Contact, ContactGroup, ContactNote, MessageSummary } from '@/types'

const toast = useToastStore()
const groups = ref<ContactGroup[]>([])
const contacts = ref<Contact[]>([])
const selectedGroup = ref('')
const keyword = ref('')
const selectedContact = ref<Contact | null>(null)
const notes = ref<ContactNote[]>([])
const correspondence = ref<MessageSummary[]>([])
const newNote = ref('')

const modalOpen = ref(false)
const form = ref({ id: '', name: '', email: '', company: '', group_id: '' })

async function load() {
  const [gRes, cRes] = await Promise.all([
    api.get<{ groups: ContactGroup[] }>('/api/contact-groups'),
    api.get<{ contacts: Contact[] }>(
      `/api/contacts?group_id=${encodeURIComponent(selectedGroup.value)}&q=${encodeURIComponent(keyword.value)}`,
    ),
  ])
  groups.value = gRes.groups
  contacts.value = cRes.contacts
}

async function openDetail(c: Contact) {
  selectedContact.value = c
  const res = await api.get<{ notes: ContactNote[]; correspondence: MessageSummary[] }>(
    `/api/contacts/${c.id}/notes`,
  )
  notes.value = res.notes
  correspondence.value = res.correspondence
}

async function addNote() {
  if (!selectedContact.value || !newNote.value.trim()) return
  await api.post(`/api/contacts/${selectedContact.value.id}/notes`, { content: newNote.value.trim() })
  newNote.value = ''
  await openDetail(selectedContact.value)
  toast.success('备注已添加')
}

async function saveContact() {
  try {
    const payload = {
      id: form.value.id || '',
      name: form.value.name,
      email: form.value.email,
      company: form.value.company || null,
      group_id: form.value.group_id || null,
    }
    if (form.value.id) await api.put(`/api/contacts/${form.value.id}`, payload)
    else await api.post('/api/contacts', payload)
    modalOpen.value = false
    toast.success('联系人已保存')
    await load()
  } catch (e) {
    toast.error((e as Error).message)
  }
}

async function deleteContact(id: string) {
  if (!window.confirm('确定删除该联系人吗？')) return
  await api.del(`/api/contacts/${id}`)
  if (selectedContact.value?.id === id) selectedContact.value = null
  toast.success('已删除')
  await load()
}

async function importCsv(e: Event) {
  const f = (e.target as HTMLInputElement).files?.[0]
  if (!f) return
  const fd = new FormData()
  fd.append('file', f)
  try {
    const res = await api.post<{ imported: number }>('/api/contacts/import-csv', fd)
    toast.success(`成功导入 ${res.imported} 位联系人`)
    await load()
  } catch (err) {
    toast.error((err as Error).message)
  }
}

function openCreate() {
  form.value = { id: '', name: '', email: '', company: '', group_id: selectedGroup.value }
  modalOpen.value = true
}

onMounted(load)
</script>

<template>
  <div class="h-full flex overflow-hidden">
    <div class="flex-1 min-w-0 flex flex-col p-6 overflow-hidden space-y-4">
      <div class="flex flex-wrap items-center justify-between gap-2">
        <h1 class="text-lg font-semibold">客户与联系人 (CRM)</h1>
        <div class="flex flex-wrap items-center gap-2">
          <AppInput v-model="keyword" placeholder="搜索姓名/邮箱/公司" class="w-48" @keyup.enter="load" />
          <select
            v-model="selectedGroup"
            class="h-9 px-3 rounded-inner text-sm bg-surface-1 hairline"
            @change="load"
          >
            <option value="">全部分组</option>
            <option v-for="g in groups" :key="g.id" :value="g.id">{{ g.name }}</option>
          </select>
          <label class="h-9 px-3 rounded-inner text-sm bg-surface-2 hairline hover:bg-surface-3 inline-flex items-center cursor-pointer">
            导入 CSV
            <input type="file" accept=".csv" class="hidden" @change="importCsv" />
          </label>
          <a
            href="/api/contacts/export-csv"
            class="h-9 px-3 rounded-inner text-sm bg-surface-2 hairline hover:bg-surface-3 inline-flex items-center"
          >
            导出 CSV
          </a>
          <AppButton variant="primary" @click="openCreate">新建联系人</AppButton>
        </div>
      </div>

      <div class="flex-1 overflow-y-auto bg-surface-1 rounded-outer hairline">
        <AppEmptyState v-if="!contacts.length" title="暂无联系人" />
        <table v-else class="w-full text-sm">
          <thead class="bg-surface-2 text-xs text-ink-muted hairline-b">
            <tr>
              <th class="text-left px-4 py-2.5">姓名</th>
              <th class="text-left px-4 py-2.5">邮箱</th>
              <th class="text-left px-4 py-2.5">公司</th>
              <th class="text-right px-4 py-2.5">操作</th>
            </tr>
          </thead>
          <tbody class="divide-y divide-[var(--border-hairline)]">
            <tr
              v-for="c in contacts"
              :key="c.id"
              class="hover:bg-surface-2 cursor-pointer"
              @click="openDetail(c)"
            >
              <td class="px-4 py-2.5 font-medium">{{ c.name }}</td>
              <td class="px-4 py-2.5 text-ink-secondary">{{ c.email }}</td>
              <td class="px-4 py-2.5 text-ink-secondary">{{ c.company || '—' }}</td>
              <td class="px-4 py-2.5 text-right space-x-2" @click.stop>
                <button class="text-xs text-red-500 hover:underline" @click="deleteContact(c.id)">删除</button>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
    </div>

    <aside
      v-if="selectedContact"
      class="fixed inset-x-0 bottom-0 max-h-[75dvh] rounded-t-[16px] shadow-2xl pb-[calc(1.25rem+env(safe-area-inset-bottom))] md:static md:w-80 md:max-h-none md:rounded-none md:shadow-none md:pb-5 shrink-0 bg-surface-1 hairline-t md:border-t-0 md:hairline-l p-5 overflow-y-auto space-y-4"
      style="z-index: var(--z-drawer)"
    >
      <div class="flex items-start justify-between">
        <div>
          <h2 class="text-base font-semibold">{{ selectedContact.name }}</h2>
          <p class="text-xs text-ink-muted">{{ selectedContact.email }}</p>
          <p v-if="selectedContact.company" class="text-xs text-ink-secondary mt-0.5">{{ selectedContact.company }}</p>
        </div>
        <button class="text-xs text-ink-muted" @click="selectedContact = null">关闭</button>
      </div>

      <div class="space-y-2">
        <h3 class="text-xs font-semibold text-ink-secondary">跟进备注</h3>
        <div class="flex gap-1.5">
          <AppInput v-model="newNote" placeholder="记录跟进情况…" @keyup.enter="addNote" />
          <AppButton size="sm" variant="primary" @click="addNote">添加</AppButton>
        </div>
        <div v-for="n in notes" :key="n.id" class="p-2.5 rounded-inner bg-surface-2 text-xs space-y-1">
          <p>{{ n.content }}</p>
          <p class="text-[11px] text-ink-muted tabular-nums">{{ formatDateTime(n.created_at) }}</p>
        </div>
      </div>

      <div class="space-y-2">
        <h3 class="text-xs font-semibold text-ink-secondary">往来邮件 ({{ correspondence.length }})</h3>
        <div v-for="m in correspondence" :key="m.id" class="p-2.5 rounded-inner bg-surface-2 text-xs">
          <div class="font-medium truncate">{{ m.subject }}</div>
          <div class="text-[11px] text-ink-muted tabular-nums">{{ formatDateTime(m.sent_at) }}</div>
        </div>
      </div>
    </aside>

    <AppModal :open="modalOpen" title="联系人信息" width="sm" @close="modalOpen = false">
      <div class="space-y-3">
        <AppInput v-model="form.name" placeholder="姓名" />
        <AppInput v-model="form.email" type="email" placeholder="邮箱地址" />
        <AppInput v-model="form.company" placeholder="公司（可选）" />
        <select v-model="form.group_id" class="w-full h-9 px-3 rounded-inner text-sm bg-surface-1 hairline">
          <option value="">不分组</option>
          <option v-for="g in groups" :key="g.id" :value="g.id">{{ g.name }}</option>
        </select>
      </div>
      <template #footer>
        <AppButton variant="ghost" @click="modalOpen = false">取消</AppButton>
        <AppButton variant="primary" @click="saveContact">保存</AppButton>
      </template>
    </AppModal>
  </div>
</template>
