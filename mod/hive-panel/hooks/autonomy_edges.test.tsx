// T37 edge cases for the panel: the conveyor line naming a looser autonomy, and the timeline's
// words for a rating (posted ones are never a rating; odd levels and reasons show as given).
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

type Conveyor = { on: boolean; decisions: unknown[]; with_organiser: string[]; autonomy?: string }

/** The kiln project as the panel's mocked hived serves it. `events` are the project's events. */
function world(on: On, events: unknown[] = [], conveyor: Conveyor = { on: true, decisions: [], with_organiser: [] }) {
  const snap: { needs_you: unknown[]; conveyor?: Conveyor; paused: unknown } = {
    needs_you: [],
    conveyor,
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
        name: 'kiln', root: `${ROOT}/`, tasks: [task('T1', 'Footer'), task('T2', 'Schema')], agents: [],
        open_questions: [], events: [], ...snap,
      })
    if (url.startsWith('/api/projects/kiln/events')) return reply(200, events)
    if (url.startsWith('/api/projects/kiln/stream')) return reply(500, '')
    if (url.startsWith('/api/projects/kiln/deliveries')) return reply(200, [])
    return reply(404, { error: 'no route' })
  })

  return { snap, clock }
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

const decided = (id: number, data: Record<string, unknown>) =>
  ({ id, ts: SINCE, project: 'kiln', kind: 'organiser.decided', task: 'T1', data: { reason: 'r', ...data } })

test('the conveyor line names only an autonomy that is looser than careful', async ($, on) => {
  const w = world(on, [], { on: true, decisions: [], with_organiser: [] })
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await settle(w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  // An older hived sends no autonomy: the line is as it was.
  expect(await ui.find({ type: 'Text', text: /^conveyor on$/ })).toBeTruthy()

  // Careful is the default, so it isn't named.
  w.snap.conveyor = { on: true, decisions: [], with_organiser: [], autonomy: 'careful' }
  await poll(w)
  expect(await ui.find({ type: 'Text', text: /^conveyor on$/ })).toBeTruthy()

  w.snap.conveyor = { on: true, decisions: [], with_organiser: [], autonomy: 'hands-off' }
  w.snap.paused = { since: SINCE, by: 'dashboard' }
  await poll(w)
  expect(await ui.find({ type: 'Text', text: /^conveyor on · hands-off, paused$/ })).toBeTruthy()

  // A value the panel doesn't know is shown as the hived sent it, not hidden or as careful.
  w.snap.conveyor = { on: true, decisions: [], with_organiser: [], autonomy: 'Hands-Off' }
  w.snap.paused = null
  await poll(w)
  expect(await ui.find({ type: 'Text', text: /^conveyor on · Hands-Off$/ })).toBeTruthy()
})

test('a posted rating is never shown as the organiser having rated', async ($, on) => {
  const events = [
    decided(1, { action: 'rate', risk: 'low', unverified: true }),
    decided(2, { action: 'rate', risk: 'high', was: 'low' }),
  ]
  const w = world(on, events)
  w.snap.needs_you = [ask('T1', 'Q1')]
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await settle(w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  await ui.press({ key: 'open:T1' })
  await settle(w)
  expect(await ui.find({ type: 'Text', text: /organiser.decided \(posted, not hived's own\)/ })).toBeTruthy()
  expect(await ui.find({ type: 'Text', text: /organiser rated it high risk \(was low\): r/ })).toBeTruthy()
  expect(await ui.find({ type: 'Text', text: /organiser rated it low risk/ })).toBeFalsy()
})

test('a rating with no level or reason, and a reason that is markup, read as given', async ($, on) => {
  const events = [
    decided(1, { action: 'rate' }),
    decided(2, { action: 'rate', risk: 'high', asks: 'money', reason: '<img src=x onerror=alert(1)>' }),
    decided(3, { action: 'rate', risk: 'critical', reason: 'two words' }),
  ]
  const w = world(on, events)
  w.snap.needs_you = [ask('T1', 'Q1')]
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  await settle(w)
  const ui = await $.ui.mount({ ...PANE, surface: 'desktop' })
  await ui.press({ key: 'open:T1' })
  await settle(w)
  // No level: a `?`, not a crash or "undefined".
  expect(await ui.find({ type: 'Text', text: /organiser rated it \? risk/ })).toBeTruthy()
  // The reason is text: the markup is shown, not run, and the asks show instead of "was".
  expect(await ui.find({ type: 'Text', text: /organiser rated it high risk, always asks: money: <img src=x onerror=alert\(1\)>/ })).toBeTruthy()
  // A level this panel doesn't know is shown as hived sent it.
  expect(await ui.find({ type: 'Text', text: /organiser rated it critical risk: two words/ })).toBeTruthy()
})
