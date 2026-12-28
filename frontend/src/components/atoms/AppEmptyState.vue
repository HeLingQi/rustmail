<script setup lang="ts">
defineProps<{ title: string; description?: string }>()
</script>

<template>
  <div class="flex flex-col items-center justify-center py-12 px-6 text-center">
    <p class="text-sm font-medium text-ink-secondary">{{ title }}</p>
    <p v-if="description" class="mt-1.5 text-xs text-ink-muted max-w-xs">{{ description }}</p>
    <div v-if="$slots.default" class="mt-4">
      <slot />
    </div>
  </div>
</template>
