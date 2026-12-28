<script setup lang="ts">
defineProps<{
  tone?: 'neutral' | 'blue' | 'green' | 'amber' | 'red'
}>()
</script>

<template>
  <span
    class="inline-flex items-center px-2 py-0.5 rounded-full text-xs font-medium whitespace-nowrap tabular-nums"
    :class="[
      tone === 'blue' && 'bg-blue-500/15 text-blue-600 dark:text-blue-400',
      tone === 'green' && 'bg-emerald-500/15 text-emerald-700 dark:text-emerald-400',
      tone === 'amber' && 'bg-amber-500/15 text-amber-700 dark:text-amber-400',
      tone === 'red' && 'bg-red-500/15 text-red-600 dark:text-red-400',
      (!tone || tone === 'neutral') && 'bg-surface-3 text-ink-secondary',
    ]"
  >
    <slot />
  </span>
</template>
