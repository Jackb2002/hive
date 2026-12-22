// T17 edge cases for the panel's hand-in: a failed take is tried again, a 409 never is, a session
// with no id takes nothing, two refreshes at once take once, and a failed hand-in is not lost.
// The happy paths are in deliver.test.tsx. Event ids here are unique per test: deliver.ts keeps
// the actions it has taken in a module-level set.
import { expect, mock, test } from 'claude-code/testing'
import type { On } from 'claude-code'

import type { Delivery } from '../types'
import { mine, waitingLine } from './deliver'

import { fixturePath } from './testpath'

const ROOT = '/Users/me/kiln'

const STATE = {
  name: 'kiln',
  root: `${ROOT}/`,
  tasks: [],
  agents: [],
  needs_you: [],
  open_questions: [],
  events: [],
}

function action(event: number, over: Partial<Delivery> & Pick<Delivery, 'to'>): Delivery {
  return { event, kind: 'task.stage', task: 'T9', text: `text of ${event}`, since: '', gone: false, ...over }
}

type Reply = { status: number; body?: unknown } | 'throw'

function world(
  on: On,
  o: {
    me: string | null
    root?: string
    pending: Delivery[]
    take?: (event: number, attempt: number) => Reply
    submitFailsFirst?: boolean
    deliveriesStatus?: number
  },
) {
  const prompts: string[] = []
  const takes: { event: number; session: string }[] = []
  const toasts: string[] = []
  const attempts = new Map<number, number>()
  let submits = 0
  let gets = 0
  let streams = 0
  const clock = mock.clock(on, { now: Date.parse('2026-12-20T10:30:00Z') })
  mock.env(on, { HOME: '/Users/me' })
  on('session.root', () => ({ value: o.root ?? ROOT }))
  on('session.id', () => {
    if (o.me === null) throw new Error('no session id yet')
    return { value: o.me }
  })
  on('session.start', (_, e) => ({ cwd: e.cwd }))
  on('process.run', () => ({ value: { exitCode: 0, stdout: `${ROOT}/.git\n`, stderr: '' } }))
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
    toasts.push(e.text)
    return { value: undefined }
  })
  on('ui.notify', () => ({ value: { isSent: true } }))
  on('prompt.submit', (_, e) => {
    submits++
    if (o.submitFailsFirst && submits === 1) throw new Error('engine busy')
    prompts.push(e.text)
    return { text: e.text }
  })
  on('http.fetch', (_, e) => {
    const url = e.url.replace('http://127.0.0.1:7473', '')
    const method = e.init?.method ?? 'GET'
    const reply = (status: number, v: unknown) => ({
      value: { status, ok: status < 400, headers: {}, text: JSON.stringify(v) },
    })
    const m = /^\/api\/projects\/kiln\/deliveries\/(\d+)$/.exec(url)
    if (method === 'POST' && m) {
      const event = Number(m[1])
      const body = JSON.parse(String(e.init?.body)) as { session: string }
      takes.push({ event, session: body.session })
      const n = (attempts.get(event) ?? 0) + 1
      attempts.set(event, n)
      const r: Reply = o.take
        ? o.take(event, n)
        : { status: 200, body: o.pending.find(d => d.event === event) }
      if (r === 'throw') throw new Error('socket hang up')
      return reply(r.status, r.body ?? {})
    }
    if (url === '/api/projects') return reply(200, [{ name: 'kiln', root: `${ROOT}/`, needs_you: 0 }])
    if (url === '/api/projects/kiln') return reply(200, STATE)
    if (url === '/api/projects/kiln/deliveries') {
      gets++
      return o.deliveriesStatus ? reply(o.deliveriesStatus, { error: 'boom' }) : reply(200, o.pending)
    }
    if (url.startsWith('/api/projects/kiln/stream')) {
      // The first stream brings a task.stage event (a refresh), then every reconnect fails, so the
      // loop refreshes on each reconnect and while it polls.
      streams++
      if (streams === 1) {
        return { value: { status: 200, ok: true, headers: {}, text: 'id: 7\ndata: {"kind":"task.stage"}\n\n' } }
      }
      return { value: { status: 500, ok: false, headers: {}, text: '' } }
    }
    return reply(404, { error: 'no route' })
  })

  return { prompts, takes, toasts, clock, gets: () => gets }
}

async function start($: Parameters<Parameters<typeof test>[1]>[0], w: ReturnType<typeof world>) {
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  for (let i = 0; i < 12; i++) await w.clock.settle()
}

test('a 500 on take is tried again on a later refresh, and the prompt goes in once', async ($, on) => {
  const d = action(801, { to: { session: 's-child', organiser: false }, text: 'send-back of T9' })
  const w = world(on, {
    me: 's-child',
    pending: [d],
    take: (_, n) => (n === 1 ? { status: 500, body: { error: 'busy' } } : { status: 200, body: d }),
  })
  await start($, w)
  expect(w.gets()).toBeGreaterThan(1)
  expect(w.takes.filter(t => t.event === 801).length).toBe(2)
  expect(w.prompts).toEqual(['send-back of T9'])
})

test('a 409 is not tried again: another session took it', async ($, on) => {
  const d = action(802, { to: { session: 's-child', organiser: false }, text: 'send-back of T9' })
  const w = world(on, { me: 's-child', pending: [d], take: () => ({ status: 409, body: { error: 'already delivered' } }) })
  await start($, w)
  expect(w.gets()).toBeGreaterThan(1)
  expect(w.takes.filter(t => t.event === 802).length).toBe(1)
  expect(w.prompts).toEqual([])
})

test('a network error on take is tried again on a later refresh', async ($, on) => {
  const d = action(803, { to: { session: 's-child', organiser: false }, text: 'send-back of T9' })
  const w = world(on, { me: 's-child', pending: [d], take: (_, n) => (n === 1 ? 'throw' : { status: 200, body: d }) })
  await start($, w)
  expect(w.takes.filter(t => t.event === 803).length).toBe(2)
  expect(w.prompts).toEqual(['send-back of T9'])
})

/** Expected to FAIL (finding): hived records the take before the prompt is queued. When the
 * submit throws, the action is taken on hived, the person sees a toast, and nothing ever reaches
 * the session: no later refresh hands it in again. */
test('a prompt that fails to submit is not lost: it is handed in on a later refresh', async ($, on) => {
  const d = action(804, { to: { session: 's-child', organiser: false }, text: 'send-back of T9' })
  const w = world(on, { me: 's-child', pending: [d], submitFailsFirst: true })
  await start($, w)
  expect(w.toasts.some(t => t.includes("couldn't hand"))).toBe(true)
  expect(w.prompts).toEqual(['send-back of T9'])
})

test('no session id yet: nothing is taken, and nothing is prompted', async ($, on) => {
  const d = action(805, { to: { session: 's-child', organiser: false }, text: 'send-back of T9' })
  const w = world(on, { me: null, pending: [d] })
  await start($, w)
  expect(w.takes).toEqual([])
  expect(w.prompts).toEqual([])
})

test("a worktree session (not the organiser) takes no organiser action", async ($, on) => {
  const d = action(806, { to: { organiser: true }, kind: 'merge.approved', task: 'T4', text: 'merge T4' })
  const w = world(on, { me: 's-child', root: `${ROOT}/.claude/worktrees/t2`, pending: [d] })
  await start($, w)
  expect(w.gets()).toBeGreaterThan(0)
  expect(w.takes).toEqual([])
  expect(w.prompts).toEqual([])
})

test('a failed deliveries read takes nothing and does not stop the pane', async ($, on) => {
  const d = action(808, { to: { session: 's-child', organiser: false }, text: 'send-back of T9' })
  const w = world(on, { me: 's-child', pending: [d], deliveriesStatus: 500 })
  await start($, w)
  expect(w.gets()).toBeGreaterThan(0)
  expect(w.takes).toEqual([])
  expect(w.prompts).toEqual([])
})

test('pure: a question with no task waits for the session that asked, and says so when it ended', () => {
  const q: Delivery = {
    event: 809,
    kind: 'question.answered',
    question: 'Q1',
    to: { session: 's-q', organiser: false },
    text: '',
    since: '',
    gone: false,
  }
  expect(waitingLine(q)).toBe('waiting for the session that asked to pick this up')
  expect(waitingLine({ ...q, gone: true })).toBe("the session that asked has ended: this waits until it's back")
})

test('pure: a session-targeted action is not the organiser’s, even for the organiser session', () => {
  const list = [
    action(810, { to: { session: 's-child', organiser: false } }),
    action(811, { to: { organiser: true } }),
  ]
  expect(mine(list, 's-organiser', true).map(d => d.event)).toEqual([811])
  expect(mine(list, 's-child', false).map(d => d.event)).toEqual([810])
  expect(mine(list, 's-nobody', false)).toEqual([])
})
