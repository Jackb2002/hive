// Files a task asked for while being built (T22): on its card, in its details and timeline.
import { expect, mock, test } from 'claude-code/testing'
import type { On } from 'claude-code'

import { fixturePath } from './testpath'

const ROOT = '/Users/me/kiln'
const SINCE = '2026-12-20T10:00:00Z'

const task = (id: string, title: string) => ({
  id, title, stage: 'needs-you', depends: [], owner: null, files: [], spec: '', done_when: [],
  ready: false, claim: null, stage_since: SINCE, blocked_reason: null,
})
const ask = (t: string, q: string) => ({ reason: 'answer', task: t, question: q, detail: '', since: SINCE })

function world(on: On) {
  const toasts: string[] = []
  const shown: { text: string; place?: string; key?: string; priority?: string }[] = []
  const snap: { needs_you: unknown[]; conveyor?: unknown; paused: unknown } = {
    needs_you: [],
    conveyor: { on: true, decisions: [], with_organiser: [] },
    paused: null,
  }
  const clock = mock.clock(on, { now: Date.parse('2026-12-20T10:30:00Z') })
  mock.env(on, { HOME: '/Users/me' })
  on('session.root', () => ({ value: ROOT }))
  on('session.start', (_, e) => ({ cwd: e.cwd }))
  on('process.run', () => ({ value: { exitCode: 0, stdout: '', stderr: '' } }))
  on('mcp.call', () => {
    throw new Error('no app session tools here')
  })
  on('fs.read', (_, e) => {
    const path = fixturePath(e.path)
    if (path === '/Users/me/.hive/token') return { value: 'tok1' }
    throw new Error(`ENOENT ${path}`)
  })
  on('command.register', (_, e) => ({ value: { command: e.name } }))
  on('ui.open', () => ({ value: { isPlaced: true } }))
  on('ui.status', () => ({ value: undefined }))
  on('ui.toast', (_, e) => {
    shown.push(e)
    return { value: undefined }
  })
  // Raised items are read from the notification: it carries the same line as the toast.
  on('ui.notify', (_, e) => {
    toasts.push(JSON.stringify(e).match(/hive · Q\d needs an answer/)?.[0] ?? JSON.stringify(e))
    return { value: { isSent: true } }
  })
  on('command.list', () => ({ value: [] }) as never)
  on('command.run', () => ({ text: '' }))
  on('http.fetch', (_, e) => {
    const url = e.url.replace('http://127.0.0.1:7473', '')
    const reply = (status: number, v: unknown) => ({
      value: { status, ok: status < 300, headers: {}, text: typeof v === 'string' ? v : JSON.stringify(v) },
    })
    if (url === '/api/projects') return reply(200, [{ name: 'kiln', root: `${ROOT}/`, needs_you: 0 }])
    if (url === '/api/projects/kiln')
      return reply(200, {
        name: 'kiln', root: `${ROOT}/`, tasks: [{ ...task('T1', 'Footer'), widened: [{ files: ['docs/a.md', 'docs/b.md'], why: 'the footer is described there', ts: SINCE }] }, task('T2', 'Schema')], agents: [],
        open_questions: [], events: [], ...snap,
      })
    if (url.startsWith('/api/projects/kiln/events'))
      return reply(200, [
        { id: 1, ts: SINCE, project: 'kiln', kind: 'organiser.decided', task: 'T1', data: { action: 'start', reason: 'ready and low risk' } },
        { id: 2, ts: SINCE, project: 'kiln', kind: 'organiser.decided', task: 'T1', data: { action: 'pass', reason: 'needs your eyes' } },
        { id: 3, ts: SINCE, project: 'kiln', kind: 'decision.returned', task: 'T1', data: { action: 'start', note: 'not yet' } },
        { id: 4, ts: SINCE, project: 'kiln', kind: 'task.files', task: 'T1', data: { added: ['docs/a.md'], why: 'a footer' } },
        { id: 5, ts: SINCE, project: 'kiln', kind: 'task.files', task: 'T1', data: { added: ['x'], why: 'no', unverified: true } },
        { id: 6, ts: SINCE, project: 'kiln', kind: 'task.files', task: 'T1', data: { added: [], removed: ['docs/c.md'], why: 'sent back' } },
      ])
    if (url.startsWith('/api/projects/kiln/stream')) return reply(500, '')
    if (url.startsWith('/api/projects/kiln/deliveries')) return reply(200, [])
    return reply(404, { error: 'no route' })
  })

  return { snap, clock, toasts, shown }
}

const PANE = {
  plugin: 'hive-panel',
  component: 'Pane',
  requestId: 'hive-board',
  props: { title: 'hive', isFocused: false, bodyColumns: 120, placement: 'dock', scroll: { offset: 0, bodyRows: 40 }, view: {} },
} as const

async function settle(w: ReturnType<typeof world>) {
  for (let i = 0; i < 5; i++) await w.clock.settle()
}

/** Lets the loop poll again (the stream answers 500 here). */
async function poll(w: ReturnType<typeof world>) {
  for (let i = 0; i < 3; i++) {
    await w.clock.advance(3000)
    await settle(w)
  }
}

test('files added to a task show on its card, its details and its timeline', async ($, on) => {
  const w = world(on)
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await settle(w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  const line = /^\+2 files: docs\/a\.md, docs\/b\.md \(the footer is described there\)$/
  expect(await ui.find({ type: 'Text', text: line })).toBeTruthy()

  await ui.press({ key: 'open:T1' })
  await settle(w)
  expect(await ui.find({ type: 'Text', text: line })).toBeTruthy()
  expect(await ui.find({ type: 'Text', text: /files added: docs\/a\.md \(a footer\)/ })).toBeTruthy()
  expect(await ui.find({ type: 'Text', text: /files taken back: docs\/c\.md \(sent back\)/ })).toBeTruthy()
  expect(await ui.find({ type: 'Text', text: /task\.files \(posted, not hived's own\)/ })).toBeTruthy()
})
