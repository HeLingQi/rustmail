<script setup lang="ts">
import { computed } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { LogOut, Moon, Sun } from 'lucide-vue-next'
import { useAuthStore } from '@/stores/auth'
import { useNavStore } from '@/stores/nav'
import { useThemeStore } from '@/stores/theme'

const route = useRoute()
const router = useRouter()
const auth = useAuthStore()
const nav = useNavStore()
const theme = useThemeStore()

const current = computed(() => route.path)

async function handleLogout() {
  await auth.logout()
  router.push('/login')
}
</script>

<template>
  <nav
    class="hidden md:flex flex-col items-center justify-between w-14 shrink-0 bg-rail text-white py-3 select-none"
    aria-label="主导航"
  >
    <div class="flex flex-col items-center gap-2">
      <button
        class="w-9 h-9 rounded-full bg-white text-rail font-bold text-sm flex items-center justify-center shadow-sm mb-2"
        title="RustMail"
        @click="router.push('/mail')"
      >
        邮
      </button>
      <router-link
        v-for="item in nav.visibleNavItems"
        :key="item.key"
        :to="item.to"
        class="w-10 h-10 rounded-inner flex flex-col items-center justify-center transition-[background-color,color,transform] duration-150 active:scale-95"
        :class="
          current.startsWith(item.to)
            ? 'bg-white/20 text-white'
            : 'text-white/75 hover:bg-white/10 hover:text-white'
        "
        :title="item.label"
      >
        <component :is="item.icon" class="w-4.5 h-4.5" :size="18" />
        <span class="text-[10px] leading-tight mt-0.5">{{ item.label }}</span>
      </router-link>
    </div>

    <div class="flex flex-col items-center gap-2">
      <button
        class="w-9 h-9 rounded-inner text-white/80 hover:bg-white/15 hover:text-white flex items-center justify-center"
        :title="theme.isDark ? '切换到浅色模式' : '切换到暗色模式'"
        @click="theme.setMode(theme.isDark ? 'light' : 'dark')"
      >
        <Sun v-if="theme.isDark" :size="18" />
        <Moon v-else :size="18" />
      </button>
      <button
        class="w-9 h-9 rounded-inner text-white/80 hover:bg-white/15 hover:text-white flex items-center justify-center"
        title="退出登录"
        @click="handleLogout"
      >
        <LogOut :size="18" />
      </button>
    </div>
  </nav>

  <!-- Mobile bottom navigation -->
  <nav
    class="md:hidden fixed bottom-0 left-0 right-0 min-h-14 pb-[env(safe-area-inset-bottom)] bg-surface-1 hairline-t flex items-center overflow-x-auto px-1"
    style="z-index: var(--z-sticky)"
    aria-label="底部导航"
  >
    <router-link
      v-for="item in nav.visibleNavItems"
      :key="item.key"
      :to="item.to"
      class="relative flex-1 min-w-[60px] flex flex-col items-center justify-center py-1.5 rounded-inner text-[11px] transition-[color,transform] duration-150 active:scale-95"
      :class="current.startsWith(item.to) ? 'text-accent font-medium' : 'text-ink-muted'"
    >
      <span
        class="absolute top-0 left-1/2 -translate-x-1/2 h-0.5 w-6 rounded-full bg-accent transition-[transform,opacity] duration-200 origin-center"
        :class="current.startsWith(item.to) ? 'opacity-100 scale-x-100' : 'opacity-0 scale-x-0'"
      />
      <component
        :is="item.icon"
        :size="18"
        class="transition-transform duration-200"
        :class="current.startsWith(item.to) ? 'scale-105' : ''"
      />
      <span class="truncate">{{ item.label }}</span>
    </router-link>
  </nav>
</template>
