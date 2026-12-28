export function formatTimeShort(ts: number): string {
  if (!ts) return ''
  const d = new Date(ts * 1000)
  const now = new Date()
  const sameDay =
    d.getFullYear() === now.getFullYear() &&
    d.getMonth() === now.getMonth() &&
    d.getDate() === now.getDate()
  if (sameDay) {
    return d.toLocaleTimeString('zh-CN', { hour: '2-digit', minute: '2-digit', hour12: false })
  }
  if (d.getFullYear() === now.getFullYear()) {
    return `${d.getMonth() + 1}月${d.getDate()}日`
  }
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`
}

export function formatDateTime(ts: number): string {
  if (!ts) return ''
  return new Date(ts * 1000).toLocaleString('zh-CN', {
    year: 'numeric',
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
    hour12: false,
  })
}

export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`
}

export function middleTruncate(name: string, maxLen = 28): string {
  if (name.length <= maxLen) return name
  const dot = name.lastIndexOf('.')
  if (dot > 0 && name.length - dot <= 8) {
    const ext = name.slice(dot)
    const keep = maxLen - ext.length - 1
    if (keep > 6) {
      return `${name.slice(0, keep)}…${ext}`
    }
  }
  return `${name.slice(0, maxLen - 1)}…`
}

export function trackStatusLabel(status: string): string {
  const map: Record<string, string> = {
    sent: '已发',
    opened: '已读',
    clicked: '已点击',
    replied: '已回复',
    bounced: '退信',
  }
  return map[status] || ''
}

export function roleLabel(role: string): string {
  const map: Record<string, string> = {
    inbox: '已收邮件',
    outbox: '待发邮件',
    sent: '已发邮件',
    drafts: '草稿箱',
    trash: '废纸篓',
    spam: '垃圾邮件',
  }
  return map[role] || role
}
