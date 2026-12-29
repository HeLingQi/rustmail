<script setup lang="ts">
import { useToastStore } from '@/stores/toast'
const toast = useToastStore()
</script>

<template>
  <TransitionGroup
    name="toast-slide"
    tag="div"
    class="fixed bottom-[calc(4.25rem+env(safe-area-inset-bottom))] left-4 right-4 md:left-auto md:bottom-5 md:right-5 md:max-w-sm flex flex-col gap-2 pointer-events-none"
    style="z-index: var(--z-toast)"
  >
    <div
      v-for="t in toast.items"
      :key="t.id"
      class="pointer-events-auto px-4 py-2.5 rounded-inner shadow-lg text-sm hairline"
      :class="[
        t.kind === 'error' && 'bg-red-600 text-white border-red-500',
        t.kind === 'success' && 'bg-emerald-600 text-white border-emerald-500',
        t.kind === 'info' && 'bg-surface-1 text-ink-primary',
      ]"
    >
      {{ t.message }}
    </div>
  </TransitionGroup>
</template>
