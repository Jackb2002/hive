// Edge cases for the needs-you toast (T35): every reason hived sends, a batch sharing one toast,
// long details, re-raise, first load, a non-organiser session and a toast the host refuses.
// The happy path is in conveyor.test.tsx.
import { expect, mock, test } from 'claude-code/testing'
import type { On } from 'claude-code'

import { fixturePath } from './testpath'

const ROOT = '/Users/me/kiln'
const SINCE = '2026-12-20T10:00:00Z'
// The app's rule for a key (ToastOptions.key): 1 to 64 letters, digits, `_` and `-`.
const KEY_OK = /^[A-Za-z0-9_-]{1,64}$/

type Shown = { text: string; place?: string; key?: string; priority?: string }

const task = (id: string, title: string, done_when: { text: string; done: boolean; manual: boolean }[] = []) => ({
  id, title, stage: 'needs-you', depends: [], owner: null, files: [], spec: '', done_when,
  ready: false, claim: null, stage_since: SINCE, blocked_reason: null,
})
const item = (reason: string, task: string | null, question: string | null, detail = '') => ({
  reason, task, question, detail, since: SINCE,
})

function world(on: On, opts: { organiser?: boolean; tasks?: unknown[]; refuseToast?: boolean } = {}) {
  const shown: Shown[] = []
  const statuses: string[] = []
  const notified: unknown[] = []
  const snap: { needs_you: unknown[]; tasks: unknown[]; paused: unknown } = {
    needs_you: [],
    tasks: opts.tasks ?? [task('T1', 'Footer')],
    paused: null,
  }
  const clock = mock.clock(on, { now: Date.parse('2026-12-20T10:30:00Z') })
  mock.env(on, { HOME: '/Users/me' })
  // A child session sits in a worktree: its root is not the main checkout, so it is not the organiser.
  on('session.root', () => ({ value: opts.organiser === false ? `${ROOT}/.claude/worktrees/t9` : ROOT }))
  on('session.start', (_, e) => ({ cwd: e.cwd }))
  on('process.run', () => ({ value: { exitCode: 0, stdout: '', stderr: '', isStdoutTruncated: false, isStderrTruncated: false } }))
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
  on('ui.status', (_, e) => {
    statuses.push(JSON.stringify(e))
    return { value: undefined }
  })
  on('ui.toast', (_, e) => {
    if (opts.refuseToast) throw new Error('toast refused')
    shown.push(e)
    return { value: undefined }
  })
  on('ui.notify', (_, e) => {
    notified.push(e)
    return { value: { isSent: true, channel: 'client' } }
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
      return reply(200, { name: 'kiln', root: `${ROOT}/`, agents: [], open_questions: [], events: [], ...snap })
    if (url.startsWith('/api/projects/kiln/stream')) return reply(500, '')
    if (url.startsWith('/api/projects/kiln/deliveries')) return reply(200, [])
    return reply(404, { error: 'no route' })
  })

  return { snap, clock, shown, notified, statuses }
}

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

test('every needs-you reason hived sends is toasted with options the app accepts', async ($, on) => {
  const w = world(on, {
    tasks: [task('T1', 'Footer', [{ text: 'open the page', done: false, manual: true }, { text: 'a', done: false, manual: true }])],
  })
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await settle(w)
  const long = `T${'x'.repeat(60)}`
  const cases: [ReturnType<typeof item>, string][] = [
    [item('manual-check', 'T1', null, '2 manual checks to tick'), 'hive · T1 2 manual checks'],
    [item('merge', 'T2', null, 'ready to merge'), 'hive · T2 ready to merge'],
    [item('decision', null, null, 'needs a decision'), 'hive · needs a decision'],
    [item('answer', null, 'Q4', ''), 'hive · Q4 needs an answer'],
    [item('permission', 'T5', null, 'waiting for a permission'), 'hive · T5 waiting for a permission'],
    [item('gate-exhausted', 'T6', null, 'the gate failed'), 'hive · T6 the gate failed'],
    // A reason this build does not name, and an id too long to be a key.
    [item('lunch', 'T7', null, 'x'), 'hive · T7 x'],
    [item('merge', long, null), `hive · ${long} ready to merge`],
  ]
  // One at a time, so each is a toast of its own.
  for (const [n] of cases) {
    w.snap.needs_you = [...w.snap.needs_you, n]
    await poll(w)
  }
  expect(w.shown.map(t => t.text)).toEqual(cases.map(([, text]) => text))
  for (const t of w.shown) {
    expect(t.place).toBe('bar')
    expect(t.key).toMatch(KEY_OK)
  }
})

test('items that arrive together share one toast, which names three and counts the rest', async ($, on) => {
  const w = world(on)
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await settle(w)
  const merges = (n: number) => Array.from({ length: n }, (_, i) => item('merge', `T${i + 1}`, null))
  w.snap.needs_you = merges(3)
  await poll(w)
  w.snap.needs_you = merges(303)
  await poll(w)
  expect(w.shown.map(t => t.text)).toEqual([
    'hive · 3 new: T1 ready to merge · T2 ready to merge · T3 ready to merge',
    'hive · 300 new: T4 ready to merge · T5 ready to merge · T6 ready to merge · and 297 more',
  ])
  // Each item still has its own notification.
  expect(w.notified.length).toBe(303)
})

test('a long detail is cut by the app, not refused: the toast still arrives', async ($, on) => {
  const w = world(on)
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await settle(w)
  w.snap.needs_you = [item('decision', 'T1', null, 'd'.repeat(5000))]
  await poll(w)
  expect(w.shown.length).toBe(1)
  expect(w.shown[0]!.text.length).toBeGreaterThan(2000)
  expect(w.shown[0]!.key).toMatch(KEY_OK)
})

test('an item raised once is not raised again while it stays, but is raised again after it leaves and comes back', async ($, on) => {
  const w = world(on)
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await settle(w)
  w.snap.needs_you = [item('answer', 'T1', 'Q1')]
  await poll(w)
  await poll(w)
  expect(w.shown.map(t => t.text)).toEqual(['hive · Q1 needs an answer'])

  w.snap.needs_you = []
  await poll(w)
  w.snap.needs_you = [item('answer', 'T1', 'Q1')]
  await poll(w)
  expect(w.shown.map(t => t.text)).toEqual(['hive · Q1 needs an answer', 'hive · Q1 needs an answer'])
  expect(w.shown[0]!.key).toBe(w.shown[1]!.key)
})

test('items already there at session start are recorded, not toasted', async ($, on) => {
  const w = world(on)
  w.snap.needs_you = [item('answer', 'T1', 'Q1'), item('merge', 'T2', null)]
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await settle(w)
  await poll(w)
  expect(w.shown).toEqual([])
})

test('a session that is not the organiser raises no toast or notification', async ($, on) => {
  const w = world(on, { organiser: false })
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await settle(w)
  w.snap.needs_you = [item('answer', 'T1', 'Q1')]
  await poll(w)
  expect(w.shown).toEqual([])
  expect(w.notified).toEqual([])
})

test('a toast the host refuses by throwing does not stop the live loop from showing later snapshots', async ($, on) => {
  const w = world(on, { refuseToast: true })
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await settle(w)
  w.snap.needs_you = [item('answer', 'T1', 'Q1')]
  await poll(w)
  w.snap.needs_you = [item('answer', 'T1', 'Q1'), item('merge', 'T2', null)]
  await poll(w)
  expect(w.statuses.some(x => /1 needs you/.test(x))).toBe(true)
  expect(w.statuses.some(x => /2 need you/.test(x))).toBe(true)
})
