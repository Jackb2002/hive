// T26 edge cases for the start press and the app's answer on the card. The happy paths are in
// starts.test.tsx; this file tries to break them: concurrent presses, claims and re-requests that
// race the press, refusals of odd shapes, failing submits and takes, and older hived.
import { expect, mock, test } from 'claude-code/testing'
import type { On } from 'claude-code'

import { refusal } from './starts'
import { fixturePath } from './testpath'

const ROOT = '/Users/me/kiln'
const ASKED = '2026-12-20T10:20:00Z'
const ASKED2 = '2026-12-20T10:25:00Z'
const PANE = {
  plugin: 'hive-panel',
  component: 'Pane',
  requestId: 'hive-board',
  surface: 'desktop',
  props: { title: 'hive', isFocused: false, bodyColumns: 120, placement: 'dock', scroll: { offset: 0, bodyRows: 40 }, view: {} },
} as const
const BAND = { plugin: 'hive-panel', component: 'AbovePrompt', surface: 'desktop', props: { hasSurvey: false } } as const

const task = (id: string, over: object = {}) => ({
  id, title: `title ${id}`, stage: 'planned', depends: [], owner: null, files: [], spec: '', done_when: [], role: null,
  ready: true, claim: null, stage_since: '2026-12-20T10:00:00Z', blocked_reason: null, start_requested: null, ...over,
})
const claimed = (id: string) =>
  task(id, { stage: 'building', ready: false, claim: { agent: 'implementer', level: 'senior', branch: 't', session: 's', since: '' } })
const startReq = (event: number, id: string, since = ASKED) => ({
  event, kind: 'start.requested', task: id, to: { organiser: true },
  text: `The person asked to start ${id}: run \`/hive:organise start ${id}\`.`, since, gone: false,
})
const mergeOk = (event: number, id: string) => ({
  event, kind: 'merge.approved', task: id, to: { organiser: true }, text: `merge of ${id} approved`, since: ASKED, gone: false,
})

type Deliv = ReturnType<typeof startReq> | ReturnType<typeof mergeOk>

type Opts = {
  tasks?: object[]
  paused?: object
  skills?: boolean
  /** Submit: 'ok' | 'drop' | 'throw' | a gate the test opens (resolves to ok). */
  submit?: 'ok' | 'drop' | 'throw' | Promise<void>
  /** Gate on command.list: the test opens it. */
  listGate?: Promise<void>
  /** The app's answer to the model's start_session call. */
  app?: () => object
  /** The app's answer as a gate: the call waits until the test opens it. */
  appGate?: Promise<void>
  appThrows?: boolean
  /** Status of a take POST by event: 200 default; 'throw' is a network error. */
  take?: (event: number) => number | 'throw'
  /** The deliveries route: list, or 'missing' for an older hived (404). */
  deliveries?: Deliv[] | 'missing'
  /** session.id throws. */
  noSessionId?: boolean
}

function world(on: On, o: Opts = {}) {
  const w = {
    prompts: [] as string[],
    /** Every take POST, failed or not. */
    attempts: [] as { event: number; status: number | 'throw' }[],
    /** Takes hived answered with 200. */
    taken: [] as number[],
    returned: [] as number[],
    toasts: [] as string[],
    mcp: [] as string[],
    appCalls: 0,
    tasks: o.tasks ?? [task('T3', { start_requested: ASKED }), task('T5')],
    paused: undefined as object | undefined,
    deliveries: (o.deliveries ?? [startReq(10, 'T3')]) as Deliv[] | 'missing',
    clock: mock.clock(on, { now: Date.parse('2026-12-20T10:30:00Z') }),
  }
  mock.env(on, { HOME: '/Users/me' })
  on('session.root', () => ({ value: ROOT }))
  on('session.id', () => {
    if (o.noSessionId) throw new Error('no session id yet')
    return { value: 's-organiser' }
  })
  on('session.start', (_, e) => ({ cwd: e.cwd }))
  on('process.run', () => ({ value: { exitCode: 0, stdout: `${ROOT}/.git\n`, stderr: '' } }))
  on('mcp.call', (_, e) => {
    w.mcp.push(e.tool)
    throw new Error('no app session tools here')
  })
  on('fs.read', (_, e) => {
    if (fixturePath(e.path) === '/Users/me/.hive/token') return { value: 'tok1' }
    throw new Error('ENOENT')
  })
  on('command.register', (_, e) => ({ value: { command: e.name } }))
  on('command.list', async () => {
    if (o.listGate) await o.listGate
    return { value: o.skills === false ? [] : [{ name: 'hive:organise', description: '' }] } as never
  })
  on('ui.open', () => ({ value: { isPlaced: true } }))
  on('ui.status', () => ({ value: undefined }))
  on('ui.toast', (_, e) => {
    w.toasts.push(e.text)
    return { value: undefined }
  })
  on('ui.notify', () => ({ value: { isSent: true } }))
  on('prompt.submit', async (_, e) => {
    w.prompts.push(e.text)
    if (o.submit === 'throw') throw new Error('engine busy')
    if (o.submit === 'drop') return { drop: 'a hook said no' }
    if (o.submit instanceof Promise) await o.submit
    return { text: e.text }
  })
  on('tool.call', async () => {
    w.appCalls++
    if (o.appThrows) throw new Error('app fell over')
    if (o.appGate) await o.appGate
    // The engine needs a `result` on every answer; the panel reads `text`, `deny` and `isError`.
    const a = (o.app?.() ?? { text: 'ok' }) as { text?: string; deny?: string }
    return { result: a.text ?? a.deny ?? 'ok', ...a } as never
  })
  on('http.fetch', (_, e) => {
    const url = e.url.replace('http://127.0.0.1:7473', '')
    const reply = (status: number, v: unknown) => ({ value: { status, ok: status < 400, headers: {}, text: JSON.stringify(v) } })
    const m = /\/deliveries\/(\d+)$/.exec(url)
    if (m) {
      const event = Number(m[1])
      const s = o.take ? o.take(event) : 200
      w.attempts.push({ event, status: s })
      if (s === 'throw') throw new Error('socket hang up')
      if (s === 200) w.taken.push(event)
      return reply(s, {})
    }
    const back = /\/deliveries\/(\d+)\/return$/.exec(url)
    if (back) {
      w.returned.push(Number(back[1]))
      w.taken = w.taken.filter(n => n !== Number(back[1]))
      return reply(200, {})
    }
    if (url === '/api/projects') return reply(200, [{ name: 'kiln', root: `${ROOT}/`, needs_you: 0 }])
    if (url === '/api/projects/kiln') {
      return reply(200, { name: 'kiln', root: `${ROOT}/`, tasks: w.tasks, agents: [], needs_you: [], open_questions: [], events: [], paused: w.paused ?? o.paused ?? null })
    }
    if (url === '/api/projects/kiln/deliveries') {
      if (w.deliveries === 'missing') return reply(404, { error: 'no route' })
      return reply(200, w.deliveries.filter(d => !w.taken.includes(d.event)))
    }
    return reply(500, '')
  })

  return w
}

type Engine = Parameters<Parameters<typeof test>[1]>[0]
type W = ReturnType<typeof world>

async function start($: Engine, w: W) {
  await $.session.start({ cwd: '/', surface: 'desktop', isInteractive: true })
  for (let i = 0; i < 8; i++) await w.clock.settle()
}

async function settle($: Engine, w: W, n = 6) {
  for (let i = 0; i < n; i++) await w.clock.settle()
}

/** The organiser's model asks the app for the child's session. */
async function modelStarts($: Engine, w: W, over: object = {}) {
  await $.tool.call({ tool: 'mcp__ccd_session__start_session', title: 'Kiln : T3 Hotkeys', initiation: 'user_asked', ...over } as never)
  await settle($, w, 4)
}

const PROMPT_T3 = 'The person pressed Start for T3 in the hive panel: run `/hive:organise start T3` now.'

test('two presses in the same tick (before the first has begun) send one prompt, not two', async ($, on) => {
  const w = world(on)
  await start($, w)
  const ui = await $.ui.mount(PANE)
  await Promise.all([ui.press({ key: 'start:T3' }), ui.press({ key: 'start:T3' })])
  await settle($, w)
  expect(w.prompts).toEqual([PROMPT_T3])
  await ui.unmount()
})

test('a second press while the first submit is still in flight sends nothing', async ($, on) => {
  let open!: () => void
  const gate = new Promise<void>(r => (open = r))
  const w = world(on, { submit: gate })
  await start($, w)
  const ui = await $.ui.mount(PANE)
  const first = ui.press({ key: 'start:T3' })
  await settle($, w)
  expect(w.prompts.length).toBe(1)
  await ui.press({ key: 'start:T3' })
  await settle($, w)
  expect(w.prompts.length).toBe(1)
  open()
  await first
  await settle($, w)
  expect(w.prompts.length).toBe(1)
  expect(w.taken).toEqual([10])
  await ui.unmount()
})

test('a claim that lands while the press is waiting on the command list sends no prompt for the claimed task', async ($, on) => {
  let open!: () => void
  const listGate = new Promise<void>(r => (open = r))
  const w = world(on, { listGate })
  await start($, w)
  const ui = await $.ui.mount(PANE)
  const press = ui.press({ key: 'start:T3' })
  await settle($, w)
  // The organiser's child claims T3 between the press and the prompt.
  w.tasks = [claimed('T3'), task('T5')]
  await w.clock.advance(4000)
  await settle($, w)
  open()
  await press
  await settle($, w)
  expect(w.prompts).toEqual([])
  await ui.unmount()
})

test('a claim that landed between the card being drawn and the press sends nothing and shows no button', async ($, on) => {
  const w = world(on)
  await start($, w)
  const ui = await $.ui.mount(PANE)
  expect(await ui.find({ key: 'start:T3' })).toBeTruthy()
  w.tasks = [claimed('T3'), task('T5')]
  await w.clock.advance(4000)
  await settle($, w)
  expect(await ui.find({ key: 'start:T3' })).toBeUndefined()
  expect(w.prompts).toEqual([])
  expect(w.taken).toEqual([])
  await ui.unmount()
})

test('hive paused after the card was drawn: the button goes, and nothing is sent or taken', async ($, on) => {
  const w = world(on)
  await start($, w)
  const ui = await $.ui.mount(PANE)
  expect(await ui.find({ key: 'start:T3' })).toBeTruthy()
  w.paused = { since: ASKED, by: 'you' }
  await w.clock.advance(4000)
  await settle($, w)
  expect(await ui.find({ key: 'start:T3' })).toBeUndefined()
  expect(w.prompts).toEqual([])
  expect(w.taken).toEqual([])
  await ui.unmount()
})

test('several requests on the band: one press starts them together, in one prompt, and takes each', async ($, on) => {
  const w = world(on, {
    tasks: [task('T3', { start_requested: ASKED }), task('T5', { start_requested: ASKED2 }), task('T7', { start_requested: '2026-12-20T10:27:00Z' })],
    deliveries: [startReq(10, 'T3'), startReq(11, 'T5', ASKED2), startReq(12, 'T7', '2026-12-20T10:27:00Z')],
  })
  await start($, w)
  const ui = await $.ui.mount(BAND)
  expect((await ui.find({ type: 'Text', text: /^hive ·/ }))?.text).toBe('hive · ▶ start requested: T3, T5, T7')
  await ui.press({ key: 'band:start' })
  await settle($, w)
  expect(w.prompts).toEqual(['The person pressed Start for T3 T5 T7 in the hive panel: run `/hive:organise start T3 T5 T7` now.'])
  expect(w.taken.sort()).toEqual([10, 11, 12])
  await ui.unmount()
})

test('one request sent and one not: the band offers only the unsent one, and its press sends only that one', async ($, on) => {
  const w = world(on, {
    tasks: [task('T3', { start_requested: ASKED }), task('T5', { start_requested: ASKED2 })],
    deliveries: [startReq(10, 'T3'), startReq(11, 'T5', ASKED2)],
  })
  await start($, w)
  const pane = await $.ui.mount(PANE)
  await pane.press({ key: 'start:T3' })
  await settle($, w)
  expect(w.prompts).toEqual([PROMPT_T3])
  const band = await $.ui.mount(BAND)
  expect(await band.find({ key: 'band:start' })).toBeTruthy()
  expect((await band.find({ key: 'band:start' }))?.text).toBe('Start T5')
  await band.press({ key: 'band:start' })
  await settle($, w)
  expect(w.prompts.length).toBe(2)
  expect(w.prompts[1]).toBe('The person pressed Start for T5 in the hive panel: run `/hive:organise start T5` now.')
  await band.unmount()
  await pane.unmount()
})

test('a re-request after a refusal shows the card with no old reason and no "again"', async ($, on) => {
  const why = 'Not started: the user did not ask for this on this turn.'
  const w = world(on, { app: () => ({ result: why, text: why, isError: true }) })
  await start($, w)
  const ui = await $.ui.mount(PANE)
  await ui.press({ key: 'start:T3' })
  await modelStarts($, w)
  expect(await ui.find({ type: 'Text', text: /did not ask/ })).toBeTruthy()
  // The person asks again: hived gives T3 a new request time.
  w.tasks = [task('T3', { start_requested: ASKED2 }), task('T5')]
  await w.clock.advance(4000)
  await settle($, w)
  expect(await ui.find({ type: 'Text', text: /did not ask/ })).toBeUndefined()
  expect((await ui.find({ key: 'start:T3' }))?.text).toBe('Start T3')
  await ui.unmount()
})

test('a refusal from the old attempt that lands after a re-request is not shown on the new request', async ($, on) => {
  let open!: () => void
  const appGate = new Promise<void>(r => (open = r))
  const why = 'Not started: the user did not ask for this on this turn.'
  const w = world(on, { appGate, app: () => ({ result: why, text: why, isError: true }) })
  await start($, w)
  const ui = await $.ui.mount(PANE)
  await ui.press({ key: 'start:T3' })
  // The model's start call is still out when the person asks again.
  const call = $.tool.call({ tool: 'mcp__ccd_session__start_session', title: 'Kiln : T3 Hotkeys', initiation: 'user_asked' } as never)
  await settle($, w)
  w.tasks = [task('T3', { start_requested: ASKED2 }), task('T5')]
  await w.clock.advance(4000)
  await settle($, w)
  open()
  await call
  await settle($, w)
  // The answer belongs to the first request; the second has not been tried.
  expect(await ui.find({ type: 'Text', text: /did not ask/ })).toBeUndefined()
  await ui.unmount()
})

test('a refusal for a task id not on the board changes no card', async ($, on) => {
  const w = world(on, { app: () => ({ text: 'Not started: nope', isError: true }) })
  await start($, w)
  await modelStarts($, w, { title: 'Kiln : T99 Ghost' })
  const ui = await $.ui.mount(PANE)
  expect(await ui.find({ type: 'Text', text: /Not started/ })).toBeUndefined()
  expect((await ui.find({ key: 'start:T3' }))?.text).toBe('Start T3')
  await ui.unmount()
})

test('a title with no task id is ignored and the app answer is returned', async ($, on) => {
  const w = world(on, { app: () => ({ text: 'Not started: no', isError: true }) })
  await start($, w)
  const r = await $.tool.call({ tool: 'mcp__ccd_session__start_session', title: 'Kiln : Hotkeys', initiation: 'user_asked' } as never)
  await settle($, w, 4)
  expect(r).toEqual({ result: 'Not started: no', text: 'Not started: no', isError: true })
  const ui = await $.ui.mount(PANE)
  expect(await ui.find({ type: 'Text', text: /Not started/ })).toBeUndefined()
  await ui.unmount()
})

test('a start call with no title at all does not throw out of the hook', async ($, on) => {
  const w = world(on, { app: () => ({ text: 'Not started: no', isError: true }) })
  await start($, w)
  let thrown: unknown
  try {
    await $.tool.call({ tool: 'mcp__ccd_session__start_session', initiation: 'user_asked' } as never)
  } catch (e) {
    thrown = e
  }
  await settle($, w, 4)
  expect(thrown).toBeUndefined()
  expect(w.appCalls).toBe(1)
})

test('a long refusal is cut to 300 characters and keeps the card usable', async ($, on) => {
  const long = `The app will not start one now. ${'x'.repeat(5000)}`
  const w = world(on, { app: () => ({ text: long, isError: true }) })
  await start($, w)
  const ui = await $.ui.mount(PANE)
  await ui.press({ key: 'start:T3' })
  await modelStarts($, w)
  const line = await ui.find({ type: 'Text', text: /^Not started: The app will not/ })
  expect(line).toBeTruthy()
  expect((line?.text ?? '').length).toBeLessThanOrEqual(300 + 'Not started: '.length)
  expect(await ui.find({ key: 'start:T3' })).toBeTruthy()
  await ui.unmount()
})

test('a multi-line refusal keeps the app\'s whole reason, not only its first line', async ($, on) => {
  const why = 'Not started: the user did not ask for this on this turn.\nTo start it, press Start on the card again.'
  const w = world(on, { app: () => ({ text: why, isError: true }) })
  await start($, w)
  const ui = await $.ui.mount(PANE)
  await ui.press({ key: 'start:T3' })
  await modelStarts($, w)
  expect(await ui.find({ type: 'Text', text: /press Start on the card again/ })).toBeTruthy()
  await ui.unmount()
})

test('a refusal that is only a line break and spaces shows a reason, not an empty line', () => {
  expect(refusal({ text: '\n   \n', isError: true })).toBe('the app gave no reason')
  expect(refusal({ text: '\r\nThe app will not start one now.', isError: true })).toBe('The app will not start one now.')
})

test('a 300-character cut does not leave half an emoji (a lone surrogate) on the card', () => {
  const cut = refusal({ text: `${'a'.repeat(299)}😀 more`, isError: true }) ?? ''
  // A lone surrogate at the end is not a valid string.
  expect(/[\uD800-\uDBFF]$/.test(cut)).toBe(false)
})

test('a refusal that names an existing session id but without the error flag is still a refusal', () => {
  expect(refusal({ text: 'Not started: local_1f92 is already open for T3' })).toBe('Not started: local_1f92 is already open for T3')
})

test('a thrown tool call: the error still reaches the model, and the card does not say the session opened', async ($, on) => {
  const w = world(on, { appThrows: true })
  await start($, w)
  const ui = await $.ui.mount(PANE)
  await ui.press({ key: 'start:T3' })
  let thrown: unknown
  try {
    await $.tool.call({ tool: 'mcp__ccd_session__start_session', title: 'Kiln : T3 Hotkeys', initiation: 'user_asked' } as never)
  } catch (e) {
    thrown = e
  }
  await settle($, w, 4)
  // The engine names the error itself; what matters is that the model got one, and no card said "opened".
  expect(thrown).toBeDefined()
  expect(await ui.find({ type: 'Text', text: /^Session opened/ })).toBeUndefined()
  await ui.unmount()
})

test('a submit that throws shows why on the card and leaves the request waiting', async ($, on) => {
  const w = world(on, { submit: 'throw' })
  await start($, w)
  const ui = await $.ui.mount(PANE)
  await ui.press({ key: 'start:T3' })
  await settle($, w)
  // Taken first, then given back.
  expect(w.returned).toEqual([10])
  expect(w.taken).toEqual([])
  expect((await ui.find({ type: 'Text', text: /didn't run: / }))?.text ?? '').toMatch(/^\/hive:organise start T3 didn't run: /)
  // The request still waits: the button is there, labelled "again" as after any answer.
  expect((await ui.find({ key: 'start:T3' }))?.text).toBe('Start T3 again')
  await ui.unmount()
})

for (const [name, status, line] of [
  ['409', 409, /^another organiser session has this start/],
  ['500', 500, /^Not sent: /],
  ['a network error', 'throw', /^Not sent: /],
] as const) {
  test(`a take answered ${name}: no prompt goes in, and the card says why`, async ($, on) => {
    const w = world(on, { take: () => status, deliveries: [startReq(20, 'T3')] })
    await start($, w)
    const ui = await $.ui.mount(PANE)
    await ui.press({ key: 'start:T3' })
    await settle($, w)
    expect(w.prompts).toEqual([])
    expect(w.attempts.map(a => a.event)).toEqual([20])
    expect(await ui.find({ type: 'Text', text: line })).toBeTruthy()
    await ui.unmount()
  })
}

test('a request another organiser window took: the first press says so, the second starts it from here', async ($, on) => {
  const w = world(on, { deliveries: [] })
  await start($, w)
  const ui = await $.ui.mount(PANE)
  await ui.press({ key: 'start:T3' })
  await settle($, w)
  expect(w.prompts).toEqual([])
  expect(await ui.find({ type: 'Text', text: /^another organiser session has this start/ })).toBeTruthy()
  await ui.press({ key: 'start:T3' })
  await settle($, w)
  expect(w.prompts).toEqual([PROMPT_T3])
  await ui.unmount()
})

test('from the band or Start ready, a request another window took never goes in, however often it is pressed', async ($, on) => {
  const w = world(on, { deliveries: [] })
  await start($, w)
  const band = await $.ui.mount(BAND)
  for (let i = 0; i < 2; i++) {
    await band.press({ key: 'band:start' })
    await settle($, w)
  }
  expect(w.prompts).toEqual([])
  expect(w.toasts.filter(t => t.startsWith('hive · T3: another organiser session')).length).toBe(2)
  await band.unmount()
  // Start ready sends the others and leaves it out.
  const pane = await $.ui.mount(PANE)
  await pane.press({ key: 'org:start' })
  await settle($, w)
  expect(w.prompts).toEqual(['The person pressed Start for T5 in the hive panel: run `/hive:organise start T5` now.'])
  await pane.unmount()
})

test("a second press before the snapshot catches up is not blamed on another window", async ($, on) => {
  const w = world(on)
  await start($, w)
  const ui = await $.ui.mount(PANE)
  await ui.press({ key: 'start:T3' })
  await ui.press({ key: 'start:T3' })
  await settle($, w)
  expect(w.attempts.map(a => a.event)).toEqual([10])
  expect(await ui.find({ type: 'Text', text: /another organiser/ })).toBeUndefined()
  await ui.unmount()
})

test('a press while the session is busy says so at once, before the prompt goes in', async ($, on) => {
  let open!: () => void
  const w = world(on, { submit: new Promise<void>(r => (open = r)) })
  await start($, w)
  const ui = await $.ui.mount(PANE)
  const press = ui.press({ key: 'org:start' })
  await settle($, w)
  // On the card and under the organiser buttons.
  expect((await ui.findAll({ type: 'Text', text: /^Asked this session to start T3 T5/ })).length).toBeGreaterThan(1)
  open()
  await press
  await ui.unmount()
})

test('an old refusal is gone when the task comes back to planned', async ($, on) => {
  const w = world(on, { tasks: [task('T5')], deliveries: [], app: () => ({ text: 'No.', isError: true }) })
  await start($, w)
  const ui = await $.ui.mount(PANE)
  await $.tool.call({ tool: 'mcp__ccd_session__start_session', title: 'Kiln : T5 X', initiation: 'user_asked' } as never)
  await settle($, w)
  expect(await ui.find({ type: 'Text', text: /^Not started: No\./ })).toBeTruthy()
  w.tasks = [task('T5', { stage_since: '2026-12-20T11:00:00Z' })]
  await w.clock.advance(4000)
  await settle($, w)
  expect(await ui.find({ type: 'Text', text: /^Not started/ })).toBeUndefined()
  await ui.unmount()
})

test('an ordinary delivery in the same list is still handed in by itself, and the start waits for its press', async ($, on) => {
  const w = world(on, { deliveries: [startReq(10, 'T3'), mergeOk(30, 'T9')] })
  await start($, w)
  expect(w.attempts.map(a => a.event)).toEqual([30])
  expect(w.prompts).toEqual([mergeOk(30, 'T9').text])
  const ui = await $.ui.mount(PANE)
  await ui.press({ key: 'start:T3' })
  await settle($, w)
  expect(w.prompts).toEqual([mergeOk(30, 'T9').text, PROMPT_T3])
  expect(w.attempts.map(a => a.event)).toEqual([30, 10])
  await ui.unmount()
})

test('the tool call hook returns the app\'s answer unchanged, whatever the shape', async ($, on) => {
  const answer = { result: 'Started session local_ab12-cd34.', text: 'Started session local_ab12-cd34.', extra: { n: 1 } }
  const w = world(on, { app: () => answer })
  await start($, w)
  const r = await $.tool.call({ tool: 'mcp__ccd_session__start_session', title: 'Kiln : T3 Hotkeys', initiation: 'user_asked' } as never)
  expect(r).toEqual(answer)
})

test('an older hived with no start_requested or deliveries: no button, no crash, Start ready still sends', async ($, on) => {
  const w = world(on, {
    tasks: [{ id: 'T3', title: 't', stage: 'planned', depends: [], owner: null, files: [], spec: '', done_when: [], role: null, ready: true, claim: null, stage_since: '', blocked_reason: null }],
    deliveries: 'missing',
  })
  await start($, w)
  const ui = await $.ui.mount(PANE)
  expect(await ui.find({ key: 'start:T3' })).toBeUndefined()
  await ui.press({ key: 'org:start' })
  await settle($, w)
  expect(w.prompts).toEqual(['The person pressed Start for T3 in the hive panel: run `/hive:organise start T3` now.'])
  await ui.unmount()
})

test('with no session id yet the press sends nothing, says so, and can be pressed again', async ($, on) => {
  const w = world(on, { noSessionId: true })
  await start($, w)
  const ui = await $.ui.mount(PANE)
  await ui.press({ key: 'start:T3' })
  await settle($, w)
  expect(w.prompts).toEqual([])
  expect(await ui.find({ type: 'Text', text: /^Not sent: this session has no id yet/ })).toBeTruthy()
  expect((await ui.find({ key: 'start:T3' }))?.text).toBe('Start T3 again')
  await ui.unmount()
})
