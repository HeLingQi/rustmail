import { defineStore } from 'pinia'
import { ref } from 'vue'
import { api, setCsrfToken } from '@/api/client'
import type { PublicUser } from '@/types'

export const useAuthStore = defineStore('auth', () => {
  const user = ref<PublicUser | null>(null)
  const authenticated = ref(false)
  const initialized = ref(false)

  function applySession(payload: {
    authenticated: boolean
    user: PublicUser | null
    csrf_token: string | null
  }) {
    authenticated.value = payload.authenticated
    user.value = payload.user
    setCsrfToken(payload.csrf_token || '')
    initialized.value = true
  }

  async function fetchMe() {
    try {
      const res = await api.get<{
        authenticated: boolean
        user: PublicUser | null
        csrf_token: string | null
      }>('/api/auth/me')
      applySession(res)
    } finally {
      initialized.value = true
    }
  }

  async function startConnectLogin() {
    const res = await api.post<{ authorize_url: string }>('/api/v1/auth/oauth/start')
    window.location.assign(res.authorize_url)
  }

  async function exchangeOAuthTicket(ticket: string) {
    const res = await api.post<{ user: PublicUser; csrf_token: string }>(
      '/api/v1/auth/oauth/exchange',
      { ticket },
    )
    user.value = res.user
    authenticated.value = true
    initialized.value = true
    setCsrfToken(res.csrf_token)
  }

  async function logout() {
    try {
      await api.post('/api/auth/logout')
    } finally {
      clearLocal()
    }
  }

  function clearLocal() {
    user.value = null
    authenticated.value = false
    setCsrfToken('')
  }

  return {
    user,
    authenticated,
    initialized,
    applySession,
    fetchMe,
    startConnectLogin,
    exchangeOAuthTicket,
    logout,
    clearLocal,
  }
})
