// T20: a task's card says when its stop gate is running or queued, and the stream's gate note
// (no id) makes the panel read the project again.
import { expect, mock, test } from 'claude-code/testing'
import type { On } from 'claude-code'

import { parseSse } from './live'
import { fixturePath } from './testpath'

const ROOT = '/Users/me/kiln'

const task = (id: string, title: string) => ({
  id, title, stage: 'building', depends: [], owner: null, files: [], spec: '', done_when: [],
  ready: false, claim: { agent: 'implementer', level: 'senior', branch: `wt/${id}`, session: null, since: '2026-12-20T10:00:00Z' },
  stage_since: '2026-12-20T10:00:00Z', blocked_reason: null,
})

function world(on: On, gates: () => unknown[] | undefined) {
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
    if (url === '/api/projects/kiln') {
      const g = gates()
      const tasks = [task('T1', 'Core'), task('T2', 'Edges')]
      return reply(200, { name: 'kiln', root: `${ROOT}/`, tasks, agents: [], needs_you: [], open_questions: [], events: [], ...(g ? { gates: g } : {}) })
    }
    if (url.startsWith('/api/projects/kiln/events')) return reply(200, [])
    if (url.startsWith('/api/projects/kiln/stream')) return reply(500, '')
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

async function settle(w: ReturnType<typeof world>) {
  for (let i = 0; i < 5; i++) await w.clock.settle()
}

test('each card says whether its gate is running or queued, and stops saying so', async ($, on) => {
  let gates: unknown[] | undefined = [
    { branch: 'wt/T1', state: 'running', position: 0, task: 'T1' },
    { branch: 'wt/T2', state: 'waiting', position: 2, task: 'T2' },
    { branch: 'main', state: 'waiting', position: 1 },
  ]
  const w = world(on, () => gates)
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await settle(w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  expect(await ui.find({ type: 'Text', text: /gate running/ })).toBeTruthy()
  expect(await ui.find({ type: 'Text', text: /gate queued, 2nd in line/ })).toBeTruthy()
  expect(await ui.find({ type: 'Text', text: /1st in line/ })).toBeFalsy()
  gates = undefined
  // The stream is down here, so the panel polls.
  await w.clock.advance(3000)
  await settle(w)
  expect(await ui.find({ type: 'Text', text: /gate (running|queued)/ })).toBeFalsy()
  await ui.unmount()
})

test("hived's gate note is read as an event with no id, so `after=` stays", () => {
  const { events, rest } = parseSse('id: 7\ndata: {"kind":"task.stage"}\n\nevent: gate\ndata: {"kind":"gate.queue"}\n\n')
  expect(events.map(e => e.id)).toEqual([7, 0])
  expect(rest).toBe('')
})
