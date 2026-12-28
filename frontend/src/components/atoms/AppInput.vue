<script setup lang="ts">
withDefaults(
  defineProps<{
    modelValue: string | number
    type?: string
    placeholder?: string
    disabled?: boolean
    error?: string
  }>(),
  { type: 'text', placeholder: '', disabled: false, error: '' },
)
const emit = defineEmits<{
  'update:modelValue': [value: string]
  keydown: [e: KeyboardEvent]
  compositionend: [e: CompositionEvent]
}>()
</script>

<template>
  <div class="w-full">
    <input
      :type="type"
      :value="modelValue"
      :placeholder="placeholder"
      :disabled="disabled"
      class="w-full h-9 px-3 rounded-inner text-sm bg-surface-1 text-ink-primary placeholder:text-ink-muted hairline input-focus transition-shadow disabled:opacity-60"
      :class="error ? 'border-red-500' : ''"
      @input="emit('update:modelValue', ($event.target as HTMLInputElement).value)"
      @keydown="emit('keydown', $event)"
      @compositionend="emit('compositionend', $event)"
    />
    <p v-if="error" class="mt-1 text-xs text-red-500">{{ error }}</p>
  </div>
</template>
