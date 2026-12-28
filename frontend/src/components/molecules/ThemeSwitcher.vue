<script setup lang="ts">
import { useThemeStore, type ThemeMode } from '@/stores/theme'
import { Monitor, Moon, Sun } from 'lucide-vue-next'

const theme = useThemeStore()
const options: { value: ThemeMode; label: string; icon: typeof Sun }[] = [
  { value: 'light', label: '浅色', icon: Sun },
  { value: 'dark', label: '暗色', icon: Moon },
  { value: 'system', label: '跟随系统', icon: Monitor },
]
</script>

<template>
  <div class="inline-flex p-1 rounded-outer bg-surface-3 gap-1">
    <button
      v-for="opt in options"
      :key="opt.value"
      class="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-inner text-xs font-medium transition-colors"
      :class="
        theme.mode === opt.value
          ? 'bg-surface-1 text-ink-primary shadow-sm'
          : 'text-ink-secondary hover:text-ink-primary'
      "
      @click="theme.setMode(opt.value)"
    >
      <component :is="opt.icon" class="w-3.5 h-3.5" />
      {{ opt.label }}
    </button>
  </div>
</template>
