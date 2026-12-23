// Edge cases for the files a task asked for while being built (T22): the card's "+n files" line
// and the timeline line, with odd and large grants and odd posted data.
import { expect, mock, test } from 'claude-code/testing'
import type { On } from 'claude-code'

import { fixturePath } from './testpath'

const ROOT = '/Users/me/kiln'
const SINCE = '2026-12-20T10:00:00Z'

const task = (id: string, title: string, widened?: unknown) => ({
  id, title, stage: 'building', depends: [], owner: null, files: [], spec: '', done_when: [],
  ready: false, claim: null, stage_since: SINCE, blocked_reason: null,
  ...(widened === undefined ? {} : { widened }),
})

function world(on: On, tasks: unknown[], events: unknown[]) {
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
  on('ui.toast', () => ({ value: undefined }))
  on('ui.notify', () => ({ value: { isSent: true } }))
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
        name: 'kiln', root: `${ROOT}/`, tasks, agents: [],
        open_questions: [], events: [], needs_you: [],
        conveyor: { on: true, decisions: [], with_organiser: [] }, paused: null,
      })
    if (url.startsWith('/api/projects/kiln/events')) return reply(200, events)
    if (url.startsWith('/api/projects/kiln/stream')) return reply(500, '')
    if (url.startsWith('/api/projects/kiln/deliveries')) return reply(200, [])
    return reply(404, { error: 'no route' })
  })
  return { clock }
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

test('two grants that share a file count it once, and both show with their reasons', async ($, on) => {
  const w = world(on, [task('T1', 'Footer', [
    { files: ['a.ts', 'b.ts'], why: 'first', ts: SINCE },
    { files: ['b.ts', 'c.ts'], why: 'second', ts: SINCE },
  ])], [])
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await settle(w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  expect(await ui.find({ type: 'Text', text: '+3 files: a.ts, b.ts (first); b.ts, c.ts (second)' })).toBeTruthy()
})

test('one granted file reads as one file, not files', async ($, on) => {
  const w = world(on, [task('T1', 'Footer', [{ files: ['docs/a.md'], why: 'a footer', ts: SINCE }])], [])
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await settle(w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  expect(await ui.find({ type: 'Text', text: '+1 file: docs/a.md (a footer)' })).toBeTruthy()
})

test('a task with no grant, or only empty ones, shows no files line', async ($, on) => {
  const w = world(on, [
    task('T1', 'Footer', []),
    task('T2', 'Schema', [{ files: [], why: 'nothing', ts: SINCE }]),
  ], [])
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await settle(w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  expect(await ui.find({ type: "Text", text: /^\+\d+ files?:/ })).toBeFalsy()
})

test('a long, non-ASCII grant is shown whole and counted', async ($, on) => {
  const many = Array.from({ length: 500 }, (_, i) => `docs/f${i}.md`)
  const w = world(on, [task('T1', 'Footer', [
    { files: [...many, 'docs/café 🙂.md'], why: 'naïve ünïcode "quoted" reason', ts: SINCE },
  ])], [])
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await settle(w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  expect(await ui.find({ type: 'Text', text: /^\+501 files: docs\/f0\.md, .*docs\/café 🙂\.md \(naïve ünïcode "quoted" reason\)$/ })).toBeTruthy()
})

test('a posted task.files whose added is not a list still renders its timeline line', async ($, on) => {
  const events = [
    { id: 1, ts: SINCE, project: 'kiln', kind: 'task.files', task: 'T1', data: { added: 'docs/a.md', why: 'posted', unverified: true } },
    { id: 2, ts: SINCE, project: 'kiln', kind: 'task.files', task: 'T1', data: { added: null, why: 'posted', unverified: true } },
  ]
  const w = world(on, [task('T1', 'Footer', [])], events)
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await settle(w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  await ui.press({ key: 'open:T1' })
  await settle(w)
  expect(await ui.find({ type: 'Text', text: /task\.files \(posted, not hived's own\)/ })).toBeTruthy()
})

test('a task.files that hived did not mark, with a non-list added, does not break the timeline', async ($, on) => {
  // hived marks every task.files it receives, so this only shows what the panel does if one got
  // through unmarked: it should not throw while rendering the timeline.
  const events = [
    { id: 1, ts: SINCE, project: 'kiln', kind: 'task.files', task: 'T1', data: { added: 'docs/a.md', why: 'unmarked' } },
  ]
  const w = world(on, [task('T1', 'Footer', [])], events)
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await settle(w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  await ui.press({ key: 'open:T1' })
  await settle(w)
  expect(await ui.find({ type: 'Text', text: /Footer/ })).toBeTruthy()
})
