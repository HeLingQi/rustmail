<script setup lang="ts">
withDefaults(
  defineProps<{
    variant?: 'primary' | 'secondary' | 'ghost' | 'danger'
    size?: 'sm' | 'md'
    disabled?: boolean
    loading?: boolean
    type?: 'button' | 'submit' | 'reset'
  }>(),
  {
    variant: 'secondary',
    size: 'md',
    disabled: false,
    loading: false,
    type: 'button',
  },
)
</script>

<template>
  <button
    :type="type"
    :disabled="disabled || loading"
    class="inline-flex items-center justify-center gap-1.5 rounded-inner font-medium transition-[background-color,color,border-color,transform,opacity] duration-150 active:scale-[0.97] disabled:active:scale-100 focus-ring disabled:opacity-50 disabled:cursor-not-allowed whitespace-nowrap"
    :class="[
      size === 'sm' ? 'h-8 px-2.5 text-xs' : 'h-9 px-3.5 text-sm',
      variant === 'primary' && 'bg-accent text-white hover:bg-accent-hover',
      variant === 'secondary' && 'bg-surface-2 text-ink-primary hairline hover:bg-surface-3',
      variant === 'ghost' && 'text-ink-secondary hover:bg-surface-3 hover:text-ink-primary',
      variant === 'danger' && 'bg-red-600 text-white hover:bg-red-700',
    ]"
  >
    <span
      v-if="loading"
      class="inline-block w-3.5 h-3.5 border-2 border-current border-t-transparent rounded-full animate-spin"
    />
    <slot />
  </button>
</template>
