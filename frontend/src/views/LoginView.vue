<script setup lang="ts">
import { computed, ref } from 'vue'
import { useRoute } from 'vue-router'
import AppButton from '@/components/atoms/AppButton.vue'
import { useAuthStore } from '@/stores/auth'

const route = useRoute()
const auth = useAuthStore()

const loading = ref(false)
const actionError = ref('')

const ERROR_MESSAGES: Record<string, string> = {
  access_denied: '已取消登录授权',
  token_exchange_failed: '登录凭证交换失败，请重试',
  introspect_failed: '账号校验失败，请重试',
  profile_fetch_failed: '获取账号信息失败，请重试',
  user_persist_failed: '登录处理失败，请重试',
  ticket_failed: '创建登录状态失败，请重试',
  server_busy: '当前登录请求较多，请稍后再试',
  exchange_failed: '登录票据已失效，请重新登录',
}

const errorText = computed(() => {
  if (actionError.value) return actionError.value
  const code = typeof route.query.error === 'string' ? route.query.error : ''
  return code ? (ERROR_MESSAGES[code] || '登录失败，请重试') : ''
})

async function handleLogin() {
  loading.value = true
  actionError.value = ''
  try {
    await auth.startConnectLogin()
  } catch (e) {
    actionError.value = (e as Error).message || '无法发起登录，请稍后重试'
    loading.value = false
  }
}
</script>

<template>
  <div class="min-h-full flex items-center justify-center px-6 pt-[calc(1.5rem+env(safe-area-inset-top))] pb-[calc(1.5rem+env(safe-area-inset-bottom))] bg-surface-0">
    <div class="w-full max-w-[380px] bg-surface-1 rounded-outer hairline shadow-lg p-8 flex flex-col items-center gap-6">
      <div class="flex flex-col items-center gap-3">
        <img src="/favicon.svg" alt="RustMail" class="w-12 h-12 rounded-inner" />
        <h1 class="text-xl font-semibold text-ink-primary tracking-tight">RustMail</h1>
        <p class="text-xs text-ink-muted">自托管安全网页邮箱客户端</p>
      </div>

      <AppButton
        type="button"
        variant="primary"
        :loading="loading"
        class="w-full h-11 text-sm font-medium"
        @click="handleLogin"
      >
        使用禾令奇互联登录
      </AppButton>

      <p v-if="errorText" class="text-xs text-red-500 text-center">{{ errorText }}</p>

      <div class="flex items-center gap-3 text-xs text-ink-muted pt-1">
        <a href="/privacy" class="hover:text-ink-primary hover:underline">隐私权政策</a>
        <span>·</span>
        <a href="/terms" class="hover:text-ink-primary hover:underline">服务条款</a>
      </div>
    </div>
  </div>
</template>
