import { createRouter, createWebHistory } from 'vue-router'
import { useAuthStore } from '@/stores/auth'
import { useMailStore } from '@/stores/mail'
import AppShell from '@/views/AppShell.vue'
import LoginView from '@/views/LoginView.vue'
import MailboxView from '@/views/MailboxView.vue'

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
        { path: 'todo', name: 'todo', component: () => import('@/views/TodoView.vue') },
        { path: 'contacts', name: 'contacts', component: () => import('@/views/ContactsView.vue') },
        { path: 'campaigns', name: 'campaigns', component: () => import('@/views/CampaignsView.vue') },
        { path: 'tracking', name: 'tracking', component: () => import('@/views/TrackingView.vue') },
        { path: 'ai', name: 'ai', component: () => import('@/views/AiView.vue') },
        { path: 'attachments', name: 'attachments', component: () => import('@/views/AttachmentsView.vue') },
        { path: 'settings', name: 'settings', component: () => import('@/views/SettingsView.vue') },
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
    await useMailStore().bootstrapSession()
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
