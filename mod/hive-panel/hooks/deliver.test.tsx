// T17: actions the person took reach the session they're for, once, as a prompt.
import { expect, mock, test } from 'claude-code/testing'
import type { On } from 'claude-code'

import { mine, waitingLine } from './deliver'

import { fixturePath } from './testpath'

const ROOT = '/Users/me/kiln'

const STATE = {
  name: 'kiln',
  root: `${ROOT}/`,
  tasks: [
    { id: 'T2', title: 'title T2', stage: 'building', depends: [], owner: null, files: [], spec: '', done_when: [], role: null, ready: false, claim: { agent: 'implementer', level: 'senior', branch: 't2', session: 's-child', since: '' }, stage_since: '2026-12-20T10:00:00Z', blocked_reason: null, approved: false },
    { id: 'T4', title: 'title T4', stage: 'needs-you', depends: [], owner: null, files: [], spec: '', done_when: [], role: null, ready: false, claim: null, stage_since: '2026-12-20T10:00:00Z', blocked_reason: null, approved: true },
  ],
  agents: [],
  needs_you: [{ reason: 'merge', task: 'T4', question: null, detail: 'ready to merge', since: '' }],
  open_questions: [],
  events: [{ id: 3, ts: '', project: 'kiln', kind: 'task.stage' }],
}

const PENDING = [
  { event: 10, kind: 'merge.approved', task: 'T4', to: { organiser: true }, text: 'The person approved T4: merge it now with /hive:merge T4.', since: '', gone: false },
  { event: 11, kind: 'task.stage', task: 'T2', to: { session: 's-child', organiser: false }, text: 'The person sent T2 back to building: “flaky”.', since: '', gone: false },
  { event: 12, kind: 'task.tick', task: 'T5', to: { session: 's-gone', organiser: false }, text: 'ticked', since: '', gone: true },
]

function world(on: On, o: { root: string; me: string; title?: string }) {
  const prompts: string[] = []
  const takes: { event: string; session: string }[] = []
  const taken = new Set<number>()
  let streams = 0
  const clock = mock.clock(on, { now: Date.parse('2026-12-20T10:30:00Z') })
  mock.env(on, { HOME: '/Users/me' })
  on('session.root', () => ({ value: o.root }))
  on('session.id', () => ({ value: o.me }))
  on('session.start', (_, e) => ({ cwd: e.cwd }))
  on('process.run', () => ({ value: { exitCode: 0, stdout: `${ROOT}/.git\n`, stderr: '' } }))
  on('mcp.call', (_, e) => {
    // Like the app's get_session: it needs a session id ("self" for this session).
    if (o.title && JSON.stringify(e).includes('"session_id":"self"')) return { value: { sessionId: o.me, title: o.title } }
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
  on('prompt.submit', (_, e) => {
    prompts.push(e.text)
    return { text: e.text }
  })
  on('http.fetch', (_, e) => {
    const url = e.url.replace('http://127.0.0.1:7473', '')
    const method = e.init?.method ?? 'GET'
    const reply = (status: number, v: unknown) => ({ value: { status, ok: status < 400, headers: {}, text: JSON.stringify(v) } })
    const m = /^\/api\/projects\/kiln\/deliveries\/(\d+)$/.exec(url)
    if (method === 'POST' && m) {
      const body = JSON.parse(String(e.init?.body)) as { session: string }
      takes.push({ event: m[1], session: body.session })
      const n = Number(m[1])
      if (taken.has(n)) return reply(409, { error: `action ${n} was already delivered` })
      taken.add(n)
      return reply(200, PENDING.find(d => d.event === n))
    }
    if (url === '/api/projects') return reply(200, [{ name: 'kiln', root: `${ROOT}/`, needs_you: 1 }])
    if (url === '/api/projects/kiln') return reply(200, STATE)
    if (url === '/api/projects/kiln/deliveries') {
      // Like a slow hived: the first two reads still list everything, taken or not.
      return reply(200, PENDING)
    }
    if (url.startsWith('/api/projects/kiln/stream')) {
      streams++
      if (streams === 1) return { value: { status: 200, ok: true, headers: {}, text: 'id: 7\ndata: {"kind":"merge.approved"}\n\n' } }
      return { value: { status: 500, ok: false, headers: {}, text: '' } }
    }
    return reply(404, { error: 'no route' })
  })

  return { prompts, takes, clock }
}

async function start($: Parameters<Parameters<typeof test>[1]>[0], w: ReturnType<typeof world>) {
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  for (let i = 0; i < 8; i++) await w.clock.settle()
}

test('the organiser takes the approval once and is prompted to merge', async ($, on) => {
  const w = world(on, { root: ROOT, me: 's-organiser' })
  await start($, w)
  expect(w.prompts).toEqual(['The person approved T4: merge it now with /hive:merge T4.'])
  // Taken once; later refreshes don't ask again, and others' actions are left alone.
  expect(w.takes).toEqual([{ event: '10', session: 's-organiser' }])
})

test('an organiser outside the main checkout is found by its title and takes the approval', async ($, on) => {
  const w = world(on, { root: '/Users/me', me: 's-organiser', title: 'Kiln : Organiser' })
  await start($, w)
  expect(w.prompts).toEqual(['The person approved T4: merge it now with /hive:merge T4.'])
  expect(w.takes).toEqual([{ event: '10', session: 's-organiser' }])
})

test("a task's session takes its own send-back and nothing else", async ($, on) => {
  const w = world(on, { root: `${ROOT}/.claude/worktrees/t2`, me: 's-child' })
  await start($, w)
  expect(w.prompts).toEqual(['The person sent T2 back to building: “flaky”.'])
  expect(w.takes).toEqual([{ event: '11', session: 's-child' }])
})

test('a waiting action shows on its card', async ($, on) => {
  const w = world(on, { root: `${ROOT}/.claude/worktrees/t9`, me: 's-nobody' })
  await start($, w)
  expect(w.prompts).toEqual([])
  const ui = await $.ui.mount({
    plugin: 'hive-panel',
    component: 'Pane',
    requestId: 'hive-board',
    surface: 'desktop',
    props: { title: 'hive', isFocused: false, bodyColumns: 120, placement: 'dock', scroll: { offset: 0, bodyRows: 40 }, view: {} },
  } as const)
  expect((await ui.find({ type: 'Text', text: /pick this up/ }))?.text).toBe("waiting for T2's session to pick this up")
  expect((await ui.find({ type: 'Text', text: /Approved/ }))?.text).toBe('Approved, waiting for the organiser session to pick it up')
  await ui.unmount()
})

test('pure: whose actions, and the waiting line', () => {
  expect(mine(PENDING, 's-child', false).map(d => d.event)).toEqual([11])
  expect(mine(PENDING, 's-child', true).map(d => d.event)).toEqual([10, 11])
  expect(waitingLine(PENDING[0])).toBe('waiting for the organiser session to pick this up')
  expect(waitingLine(PENDING[2])).toBe("T5's session has ended: this waits until it's back")
})
