import { createApp } from 'vue'
import { createPinia } from 'pinia'
import App from './App.vue'
import router from './router'
import { setUnauthorizedHandler } from './api/client'
import { useAuthStore } from './stores/auth'
import { useThemeStore } from './stores/theme'
import './styles.css'

const app = createApp(App)
const pinia = createPinia()
app.use(pinia)
app.use(router)

useThemeStore(pinia).init()
setUnauthorizedHandler(() => {
  useAuthStore(pinia).clearLocal()
  if (router.currentRoute.value.path !== '/login') {
    router.push('/login')
  }
})

const currentUrl = new URL(window.location.href)
if (currentUrl.searchParams.has('_v')) {
  currentUrl.searchParams.delete('_v')
  window.history.replaceState(null, '', currentUrl.pathname + currentUrl.search + currentUrl.hash)
}

app.mount('#app')

if (import.meta.env.PROD && 'serviceWorker' in navigator) {
  window.addEventListener('load', () => {
    navigator.serviceWorker
      .register('/sw.js', { updateViaCache: 'none' })
      .then((reg) => reg.update().catch(() => {}))
      .catch(() => {})
  })
}
