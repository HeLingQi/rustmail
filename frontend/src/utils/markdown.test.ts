import assert from 'node:assert/strict'
import test from 'node:test'
import { renderMarkdown } from './markdown.ts'

test('escapes raw HTML and rejects unsafe link schemes', () => {
  const html = renderMarkdown('<script>alert(1)</script> [x](javascript:alert(1)) [y](data:text/html,1)')
  assert.ok(!html.includes('<script>'))
  assert.ok(html.includes('&lt;script&gt;alert(1)&lt;/script&gt;'))
  assert.ok(!html.includes('href="javascript:'))
  assert.ok(!html.includes('href="data:'))
})

test('keeps URL attributes intact when URLs contain markdown chars, quotes, or query params', () => {
  const html = renderMarkdown(
    "[doc](https://example.com/a__b__c/*d*/~~e~~?x=1&y=2) [book](https://en.wikipedia.org/wiki/O'Reilly)",
  )
  assert.ok(html.includes('href="https://example.com/a__b__c/*d*/~~e~~?x=1&amp;y=2"'))
  assert.ok(html.includes('href="https://en.wikipedia.org/wiki/O&#39;Reilly"'))
  assert.ok(!html.includes('&amp;#39;'))
  assert.ok(!html.includes('<strong>b</strong>'))
  assert.ok(!html.includes('<em>d</em>'))
  assert.ok(!html.includes('<del>e</del>'))
})

test('supports bold and inline code nested inside link labels and strips backticked URLs', () => {
  const html = renderMarkdown('[**加粗** `code`](https://example.com/ok) [bad](https://example.com/`x`)')
  assert.ok(
    html.includes(
      '<a href="https://example.com/ok" target="_blank" rel="noopener noreferrer"><strong>加粗</strong> <code>code</code></a>',
    ),
  )
  assert.ok(!html.includes('href="https://example.com/<code>'))
})

test('renders tables, fenced code blocks, lists, and ignores injected NUL placeholders', () => {
  const md = [
    '### 摘要',
    '',
    '- 第一项',
    '- 第二项',
    '',
    '| 列1 | 列2 |',
    '| --- | --- |',
    '| 值1 | **值2** |',
    '',
    '```js',
    'const x = "<tag>"',
    '```',
    '',
    '\u0000BLOCK0\u0000 \u0000CODE0\u0000 \u0000LINK0\u0000',
  ].join('\n')
  const html = renderMarkdown(md)
  assert.ok(html.includes('<h4>摘要</h4>'))
  assert.ok(html.includes('<ul><li>第一项</li><li>第二项</li></ul>'))
  assert.ok(html.includes('<table><thead><tr><th>列1</th><th>列2</th></tr></thead><tbody><tr><td>值1</td><td><strong>值2</strong></td></tr></tbody></table>'))
  assert.ok(html.includes('<pre><code>const x = &quot;&lt;tag&gt;&quot;</code></pre>'))
  assert.ok(!html.includes('\u0000'))
  assert.ok(html.includes('BLOCK0 CODE0 LINK0'))
})
