// Conveyor mode in the panel: the "conveyor on" line, items the organiser has first (listed
// last, marked, not toasted until passed on), and words for its two event kinds.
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
        name: 'kiln', root: `${ROOT}/`, tasks: [task('T1', 'Footer'), task('T2', 'Schema')], agents: [],
        open_questions: [], events: [], ...snap,
      })
    if (url.startsWith('/api/projects/kiln/events'))
      return reply(200, [
        { id: 1, ts: SINCE, project: 'kiln', kind: 'organiser.decided', task: 'T1', data: { action: 'start', reason: 'ready and low risk' } },
        { id: 2, ts: SINCE, project: 'kiln', kind: 'organiser.decided', task: 'T1', data: { action: 'pass', reason: 'needs your eyes' } },
        { id: 3, ts: SINCE, project: 'kiln', kind: 'decision.returned', task: 'T1', data: { action: 'start', note: 'not yet' } },
        { id: 4, ts: SINCE, project: 'kiln', kind: 'organiser.decided', task: 'T1', data: { action: 'rate', risk: 'medium', was: 'high', reason: 'a route' } },
        { id: 5, ts: SINCE, project: 'kiln', kind: 'organiser.decided', task: 'T1', data: { action: 'rate', risk: 'high', asks: 'money', reason: 'paid API' } },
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

test('what the organiser has first is marked, not toasted or counted, until it is passed on', async ($, on) => {
  const w = world(on)
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await settle(w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  expect(await ui.find({ type: 'Text', text: /^conveyor on$/ })).toBeTruthy()

  w.snap.needs_you = [ask('T1', 'Q1'), ask('T2', 'Q2')]
  w.snap.conveyor = { on: true, decisions: [], with_organiser: ['Q1'] }
  await poll(w)
  expect(w.toasts).toEqual(['hive · Q2 needs an answer'])
  expect(await ui.find({ type: 'Text', text: /^with the organiser$/ })).toBeTruthy()
  expect(await ui.find({ type: 'Text', text: /kiln .*1 needs you/ })).toBeTruthy()

  // Passed on: now the person's, so it is raised and the mark goes.
  w.snap.conveyor = { on: true, decisions: [], with_organiser: [] }
  await poll(w)
  expect(w.toasts).toEqual(['hive · Q2 needs an answer', 'hive · Q1 needs an answer'])
  expect(await ui.find({ type: 'Text', text: /^with the organiser$/ })).toBeFalsy()

  w.snap.paused = { since: SINCE, by: 'dashboard' }
  await poll(w)
  expect(await ui.find({ type: 'Text', text: /^conveyor on, paused$/ })).toBeTruthy()
})

test('a new needs-you item is toasted with options the app accepts', async ($, on) => {
  const w = world(on)
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await settle(w)
  w.snap.needs_you = [ask('T1', 'Q1'), { ...ask('T1', 'Q1'), reason: 'merge' }]
  await poll(w)
  // One toast for both: a second line waiting on the bar would be pushed out by a third.
  // The test runner drops a toast the app would refuse (ToastOptions), so it never gets here.
  expect(w.shown.map(t => t.text)).toEqual(['hive · 2 new: Q1 needs an answer · T1 ready to merge'])
  expect(w.shown[0]?.place).toBe('bar')
  expect(w.shown[0]?.key).toMatch(/^[A-Za-z0-9_-]{1,64}$/)
})

test('a hived without conveyor shows no conveyor line and toasts as before', async ($, on) => {
  const w = world(on)
  delete w.snap.conveyor
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await settle(w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  w.snap.needs_you = [ask('T1', 'Q1')]
  await poll(w)
  expect(w.toasts).toEqual(['hive · Q1 needs an answer'])
  expect(await ui.find({ type: 'Text', text: /conveyor/ })).toBeFalsy()
  expect(await ui.find({ type: 'Text', text: /with the organiser/ })).toBeFalsy()
})

test('the conveyor line names a looser autonomy setting', async ($, on) => {
  const w = world(on)
  w.snap.conveyor = { on: true, decisions: [], with_organiser: [], autonomy: 'careful' }
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await settle(w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  expect(await ui.find({ type: 'Text', text: /^conveyor on$/ })).toBeTruthy()

  w.snap.conveyor = { on: true, decisions: [], with_organiser: [], autonomy: 'hands-off' }
  await poll(w)
  expect(await ui.find({ type: 'Text', text: /^conveyor on · hands-off$/ })).toBeTruthy()

  w.snap.conveyor = { on: true, decisions: [], with_organiser: [], autonomy: 'balanced' }
  w.snap.paused = { since: SINCE, by: 'dashboard' }
  await poll(w)
  expect(await ui.find({ type: 'Text', text: /^conveyor on · balanced, paused$/ })).toBeTruthy()
})

test('the timeline puts a rating in words', async ($, on) => {
  const w = world(on)
  w.snap.needs_you = [ask('T1', 'Q1')]
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await settle(w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  await ui.press({ key: 'open:T1' })
  await settle(w)
  expect(await ui.find({ type: 'Text', text: /organiser rated it medium risk \(was high\): a route/ })).toBeTruthy()
  expect(await ui.find({ type: 'Text', text: /organiser rated it high risk, always asks: money: paid API/ })).toBeTruthy()
})

test('the timeline puts the two conveyor events in words', async ($, on) => {
  const w = world(on)
  w.snap.needs_you = [ask('T1', 'Q1')]
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await settle(w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  await ui.press({ key: 'open:T1' })
  await settle(w)
  expect(await ui.find({ type: 'Text', text: /organiser decided \(start\): ready and low risk/ })).toBeTruthy()
  expect(await ui.find({ type: 'Text', text: /organiser passed it to you: needs your eyes/ })).toBeTruthy()
  expect(await ui.find({ type: 'Text', text: /decision sent back \(start\): not yet/ })).toBeTruthy()
})
