<script lang="ts">
let openSheetCount = 0
let prevBodyOverflow = ''

function lockBodyScroll() {
  if (openSheetCount === 0) {
    prevBodyOverflow = document.body.style.overflow
    document.body.style.overflow = 'hidden'
  }
  openSheetCount += 1
}

function unlockBodyScroll() {
  if (openSheetCount <= 0) return
  openSheetCount -= 1
  if (openSheetCount === 0) {
    document.body.style.overflow = prevBodyOverflow
  }
}
</script>

<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import { X } from 'lucide-vue-next'

const props = withDefaults(
  defineProps<{
    open: boolean
    title: string
    width?: 'sm' | 'md' | 'lg'
    dirty?: boolean
    alertDialog?: boolean
  }>(),
  { width: 'md', dirty: false, alertDialog: false },
)
const emit = defineEmits<{ close: [] }>()

const snapMode = ref<'half' | 'full'>('full')
const dragY = ref(0)
const isDragging = ref(false)
let touchStartY = 0
let touchStartTime = 0
let scrollLocked = false

const widthClass = computed(() =>
  props.width === 'sm'
    ? 'modal-panel-sm'
    : props.width === 'lg'
      ? 'modal-panel-lg'
      : 'modal-panel-md',
)

const snapHeightClass = computed(() =>
  snapMode.value === 'half' ? 'max-h-[var(--sheet-half)]' : 'max-h-[var(--sheet-full)]',
)

const panelStyle = computed(() => {
  if (!isDragging.value && dragY.value === 0) return undefined
  return {
    transform: `translateY(${dragY.value}px)`,
    transition: isDragging.value ? 'none' : 'transform 220ms cubic-bezier(0.16, 1, 0.3, 1)',
  }
})

function syncScrollLock(active: boolean) {
  if (active && !scrollLocked) {
    lockBodyScroll()
    scrollLocked = true
  } else if (!active && scrollLocked) {
    unlockBodyScroll()
    scrollLocked = false
  }
}

watch(
  () => props.open,
  (val) => {
    if (val) {
      snapMode.value = props.width === 'sm' ? 'half' : 'full'
      dragY.value = 0
      isDragging.value = false
    }
    syncScrollLock(val)
  },
  { immediate: true },
)

function requestClose() {
  if (props.alertDialog) return
  if (props.dirty && !window.confirm('当前内容尚未保存，确定放弃修改并关闭吗？')) return
  emit('close')
}

function toggleSnap() {
  snapMode.value = snapMode.value === 'half' ? 'full' : 'half'
}

function onTouchStart(e: TouchEvent) {
  if (window.innerWidth >= 768 || e.touches.length !== 1) return
  touchStartY = e.touches[0].clientY
  touchStartTime = performance.now()
  isDragging.value = true
}

function onTouchMove(e: TouchEvent) {
  if (!isDragging.value || e.touches.length !== 1) return
  const dy = e.touches[0].clientY - touchStartY
  if (dy > 0 && !props.alertDialog) {
    dragY.value = dy
  } else {
    dragY.value = 0
  }
}

function onTouchEnd(e: TouchEvent) {
  if (!isDragging.value) return
  const endY = e.changedTouches[0]?.clientY ?? touchStartY
  const dy = endY - touchStartY
  const dt = Math.max(1, performance.now() - touchStartTime)
  const velocity = dy / dt
  isDragging.value = false
  dragY.value = 0

  if (!props.alertDialog && (dy > 90 || (dy > 40 && velocity > 0.45))) {
    requestClose()
  } else if (dy < -40 && snapMode.value === 'half') {
    snapMode.value = 'full'
  }
}

function onKey(e: KeyboardEvent) {
  if (e.key === 'Escape' && props.open) requestClose()
}

onMounted(() => window.addEventListener('keydown', onKey))
onUnmounted(() => {
  window.removeEventListener('keydown', onKey)
  syncScrollLock(false)
})
</script>

<template>
  <Teleport to="body">
    <Transition name="sheet-fade">
      <div
        v-if="open"
        class="fixed inset-0 flex items-end md:items-center justify-center p-0 md:p-4 bg-black/45 backdrop-blur-[1px]"
        style="z-index: var(--z-modal)"
        role="dialog"
        aria-modal="true"
        @pointerdown.self="requestClose"
      >
        <div
          class="sheet-panel w-full flex flex-col bg-surface-1 text-ink-primary rounded-t-[16px] rounded-b-none md:rounded-outer shadow-2xl hairline overflow-hidden md:max-h-[90dvh]"
          :class="[widthClass, snapHeightClass]"
          :style="panelStyle"
        >
          <!-- Mobile grab handle -->
          <div
            class="md:hidden flex justify-center pt-2.5 pb-1.5 touch-none cursor-grab shrink-0 select-none"
            @touchstart.passive="onTouchStart"
            @touchmove.passive="onTouchMove"
            @touchend="onTouchEnd"
            @touchcancel="onTouchEnd"
            @click="toggleSnap"
          >
            <span class="w-10 h-1 rounded-full bg-ink-muted/35" />
          </div>

          <div
            class="flex items-center justify-between px-5 pt-1 pb-3 md:py-3.5 hairline-b shrink-0 touch-none md:touch-auto"
            @touchstart.passive="onTouchStart"
            @touchmove.passive="onTouchMove"
            @touchend="onTouchEnd"
            @touchcancel="onTouchEnd"
          >
            <h3 class="text-base font-semibold truncate pr-2">{{ title }}</h3>
            <button
              v-if="!alertDialog"
              class="p-1.5 rounded-inner text-ink-muted hover:bg-surface-3 hover:text-ink-primary shrink-0"
              aria-label="关闭"
              @click="requestClose"
            >
              <X class="w-4 h-4" />
            </button>
          </div>

          <div
            class="px-5 py-4 md:p-5 overflow-y-auto overscroll-contain flex-1"
            :class="!$slots.footer && 'pb-[calc(1rem+env(safe-area-inset-bottom))] md:pb-5'"
          >
            <slot />
          </div>

          <div
            v-if="$slots.footer"
            class="flex flex-wrap items-center justify-end gap-2 px-5 pt-3 pb-[calc(0.75rem+env(safe-area-inset-bottom))] md:py-3 bg-surface-2 hairline-t shrink-0"
          >
            <slot name="footer" />
          </div>
        </div>
      </div>
    </Transition>
  </Teleport>
</template>
