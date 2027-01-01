const HTML_ESCAPE_MAP: Record<string, string> = {
  '&': '&amp;',
  '<': '&lt;',
  '>': '&gt;',
  '"': '&quot;',
  "'": '&#39;',
}

function escapeHtml(text: string): string {
  return text.replace(/[&<>"']/g, (ch) => HTML_ESCAPE_MAP[ch])
}

function safeUrl(raw: string): string | null {
  const trimmed = raw.trim()
  if (!trimmed || trimmed.includes('\u0000')) return null
  const unescaped = trimmed.replace(/&amp;/g, '&')
  if (/^(https?:\/\/|mailto:)/i.test(unescaped) && !/[\s"<>]/.test(unescaped)) {
    return trimmed
  }
  return null
}

function formatEmphasis(s: string): string {
  return s
    .replace(/\*\*([^*]+)\*\*/g, '<strong>$1</strong>')
    .replace(/__([^_]+)__/g, '<strong>$1</strong>')
    .replace(/~~([^~]+)~~/g, '<del>$1</del>')
    .replace(/(^|[^\*])\*([^*\n]+)\*(?!\*)/g, '$1<em>$2</em>')
}

function renderInline(raw: string): string {
  const escaped = escapeHtml(raw)
  const codeSpans: string[] = []
  let s = escaped.replace(/`([^`\n]+)`/g, (_, code: string) => {
    const idx = codeSpans.push(`<code>${code}</code>`) - 1
    return `\u0000CODE${idx}\u0000`
  })

  // Stash rendered <a> tags before emphasis formatting so URLs containing __, *, or ~~ stay intact.
  const linkSpans: string[] = []
  s = s.replace(/\[([^\]]+)\]\(([^)\s]+)\)/g, (match, label: string, url: string) => {
    const safe = safeUrl(url)
    if (!safe) return match
    const idx =
      linkSpans.push(
        `<a href="${safe}" target="_blank" rel="noopener noreferrer">${formatEmphasis(label)}</a>`,
      ) - 1
    return `\u0000LINK${idx}\u0000`
  })

  s = formatEmphasis(s)
  s = s.replace(/\u0000LINK(\d+)\u0000/g, (_, idx: string) => linkSpans[Number(idx)] ?? '')
  return s.replace(/\u0000CODE(\d+)\u0000/g, (_, idx: string) => codeSpans[Number(idx)] ?? '')
}

function splitTableRow(line: string): string[] {
  return line
    .trim()
    .replace(/^\|/, '')
    .replace(/\|$/, '')
    .split('|')
    .map((c) => c.trim())
}

function isTableSeparator(line: string): boolean {
  const cells = splitTableRow(line)
  return cells.length > 0 && cells.every((c) => /^:?-{3,}:?$/.test(c))
}

export function renderMarkdown(src: string): string {
  if (!src) return ''
  const normalized = src.replace(/\u0000/g, '').replace(/\r\n?/g, '\n')

  // Extract fenced code blocks first so their contents stay untouched except for HTML escaping.
  const codeBlocks: string[] = []
  const withPlaceholders = normalized.replace(/```[^\n]*\n([\s\S]*?)```/g, (_, code: string) => {
    const idx = codeBlocks.push(`<pre><code>${escapeHtml(code.replace(/\n$/, ''))}</code></pre>`) - 1
    return `\n\u0000BLOCK${idx}\u0000\n`
  })

  const lines = withPlaceholders.split('\n')
  const out: string[] = []
  let i = 0

  while (i < lines.length) {
    const line = lines[i]
    const trimmed = line.trim()

    if (!trimmed) {
      i += 1
      continue
    }

    const blockMatch = trimmed.match(/^\u0000BLOCK(\d+)\u0000$/)
    if (blockMatch) {
      out.push(codeBlocks[Number(blockMatch[1])] ?? '')
      i += 1
      continue
    }

    if (/^([-*_]){3,}$/.test(trimmed)) {
      out.push('<hr>')
      i += 1
      continue
    }

    const headingMatch = trimmed.match(/^(#{1,6})\s+(.*)$/)
    if (headingMatch) {
      const level = headingMatch[1].length <= 2 ? 'h3' : 'h4'
      out.push(`<${level}>${renderInline(headingMatch[2])}</${level}>`)
      i += 1
      continue
    }

    if (trimmed.startsWith('>')) {
      const quoteLines: string[] = []
      while (i < lines.length && lines[i].trim().startsWith('>')) {
        quoteLines.push(lines[i].trim().replace(/^>\s?/, ''))
        i += 1
      }
      out.push(`<blockquote>${quoteLines.map(renderInline).join('<br>')}</blockquote>`)
      continue
    }

    if (trimmed.includes('|') && i + 1 < lines.length && isTableSeparator(lines[i + 1])) {
      const headers = splitTableRow(trimmed)
      i += 2
      const rows: string[][] = []
      while (i < lines.length && lines[i].trim().includes('|') && lines[i].trim()) {
        rows.push(splitTableRow(lines[i]))
        i += 1
      }
      const thead = `<thead><tr>${headers.map((h) => `<th>${renderInline(h)}</th>`).join('')}</tr></thead>`
      const tbody = rows.length
        ? `<tbody>${rows
            .map((r) => `<tr>${headers.map((_, idx) => `<td>${renderInline(r[idx] ?? '')}</td>`).join('')}</tr>`)
            .join('')}</tbody>`
        : ''
      out.push(`<div class="md-table-wrap"><table>${thead}${tbody}</table></div>`)
      continue
    }

    if (/^([-*•])\s+/.test(trimmed)) {
      const items: string[] = []
      while (i < lines.length && /^([-*•])\s+/.test(lines[i].trim())) {
        items.push(`<li>${renderInline(lines[i].trim().replace(/^([-*•])\s+/, ''))}</li>`)
        i += 1
      }
      out.push(`<ul>${items.join('')}</ul>`)
      continue
    }

    if (/^\d+[.)]\s+/.test(trimmed)) {
      const items: string[] = []
      while (i < lines.length && /^\d+[.)]\s+/.test(lines[i].trim())) {
        items.push(`<li>${renderInline(lines[i].trim().replace(/^\d+[.)]\s+/, ''))}</li>`)
        i += 1
      }
      out.push(`<ol>${items.join('')}</ol>`)
      continue
    }

    const paraLines: string[] = []
    while (i < lines.length) {
      const cur = lines[i].trim()
      if (
        !cur ||
        /^\u0000BLOCK\d+\u0000$/.test(cur) ||
        /^([-*_]){3,}$/.test(cur) ||
        /^(#{1,6})\s+/.test(cur) ||
        cur.startsWith('>') ||
        /^([-*•])\s+/.test(cur) ||
        /^\d+[.)]\s+/.test(cur) ||
        (cur.includes('|') && i + 1 < lines.length && isTableSeparator(lines[i + 1]))
      ) {
        break
      }
      paraLines.push(renderInline(cur))
      i += 1
    }
    out.push(`<p>${paraLines.join('<br>')}</p>`)
  }

  return out.join('\n')
}
