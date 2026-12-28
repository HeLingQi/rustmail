import { createRouter, createWebHistory } from 'vue-router'
import { useAuthStore } from '@/stores/auth'
import AppShell from '@/views/AppShell.vue'
import LoginView from '@/views/LoginView.vue'
import MailboxView from '@/views/MailboxView.vue'
import TodoView from '@/views/TodoView.vue'
import ContactsView from '@/views/ContactsView.vue'
import CampaignsView from '@/views/CampaignsView.vue'
import TrackingView from '@/views/TrackingView.vue'
import AiView from '@/views/AiView.vue'
import AttachmentsView from '@/views/AttachmentsView.vue'
import SettingsView from '@/views/SettingsView.vue'

const router = createRouter({
  history: createWebHistory(),
  routes: [
    { path: '/login', name: 'login', component: LoginView, meta: { public: true } },
    {
      path: '/',
      component: AppShell,
      redirect: '/mail',
      children: [
        { path: 'mail', name: 'mail', component: MailboxView },
        { path: 'todo', name: 'todo', component: TodoView },
        { path: 'contacts', name: 'contacts', component: ContactsView },
        { path: 'campaigns', name: 'campaigns', component: CampaignsView },
        { path: 'tracking', name: 'tracking', component: TrackingView },
        { path: 'ai', name: 'ai', component: AiView },
        { path: 'attachments', name: 'attachments', component: AttachmentsView },
        { path: 'settings', name: 'settings', component: SettingsView },
      ],
    },
    { path: '/:pathMatch(.*)*', redirect: '/mail' },
  ],
})

function consumeOAuthTicketFromHash(): string | null {
  const hash = window.location.hash
  if (!hash || !hash.includes('oauth_ticket=')) return null
  const params = new URLSearchParams(hash.slice(1))
  const ticket = params.get('oauth_ticket')
  window.history.replaceState(null, '', window.location.pathname + window.location.search)
  return ticket && ticket.trim() ? ticket.trim() : null
}

router.beforeEach(async (to) => {
  const auth = useAuthStore()
  const ticket = consumeOAuthTicketFromHash()
  if (ticket) {
    try {
      await auth.exchangeOAuthTicket(ticket)
      return '/mail'
    } catch {
      auth.clearLocal()
      return '/login?error=exchange_failed'
    }
  }
  if (!auth.initialized) {
    await auth.fetchMe()
  }
  if (!to.meta.public && !auth.authenticated) {
    return '/login'
  }
  if (to.path === '/login' && auth.authenticated) {
    return '/mail'
  }
  return true
})

export default router
